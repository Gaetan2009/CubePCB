//! Serial transport for GRBL, including Bluetooth SPP ports exposed by the OS.
use anyhow::{anyhow, Result};
use serialport::{SerialPort, SerialPortType};
use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{self, Write},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const BAUD: u32 = 115_200;
const POLL_INTERVAL: Duration = Duration::from_millis(200);
const POLL_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const CONTROL_LINE_GAP: Duration = Duration::from_millis(25);
const READ_TIMEOUT: Duration = Duration::from_millis(100);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const SILENCE_TIMEOUT: Duration = Duration::from_secs(5);
const HOMING_TIMEOUT: Duration = Duration::from_secs(90);

struct Journal(Option<File>);

impl Journal {
    fn open(new_job: bool) -> Self {
        Self(
            OpenOptions::new()
                .create(true)
                .write(true)
                .append(!new_job)
                .truncate(new_job)
                .open("cubepcb-debug.log")
                .ok(),
        )
    }

    fn record(&mut self, message: impl std::fmt::Display) {
        if let Some(file) = &mut self.0 {
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let _ = writeln!(file, "{time} {message}");
        }
    }
}

#[derive(Debug)]
pub enum Event {
    Probing(String),
    Connected(String),
    Line(String),
    Disconnected(String),
    Progress(usize, usize),
}

pub struct Link {
    tx: Sender<String>,
    pub rx: Receiver<Event>,
}

impl Link {
    pub fn open(port: String) -> Result<Self> {
        Self::spawn(Some(port))
    }

    pub fn detect() -> Result<Self> {
        Self::spawn(None)
    }

    fn spawn(port: Option<String>) -> Result<Self> {
        let (tx, cmd) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        thread::Builder::new()
            .name("cubepcb-grbl".into())
            .spawn(move || {
                let mut journal = Journal::open(false);
                if let Err(error) = worker(port, &cmd, &events, &mut journal) {
                    journal.record(format_args!("DISCONNECT {error}"));
                    let _ = events.send(Event::Disconnected(error.to_string()));
                }
            })?;
        Ok(Self { tx, rx })
    }

    pub fn send(&self, command: &str) -> Result<()> {
        self.tx
            .send(command.to_owned())
            .map_err(|_| anyhow!("Thread série arrêté"))
    }
}

pub fn ports() -> Vec<String> {
    let mut list = serialport::available_ports().unwrap_or_default();
    list.sort_by_key(|port| !matches!(port.port_type, SerialPortType::UsbPort(_)));
    list.into_iter().map(|port| port.port_name).collect()
}

#[derive(Default)]
struct FrameReader {
    line: Vec<u8>,
}

impl FrameReader {
    fn receive(&mut self, serial: &mut dyn SerialPort) -> io::Result<Vec<String>> {
        let mut bytes = [0; 512];
        let count = match serial.read(&mut bytes) {
            Ok(count) => count,
            Err(error) if transient(&error) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut frames = Vec::new();
        for &byte in &bytes[..count] {
            if byte == b'\n' || byte == b'\r' {
                self.finish(&mut frames);
                continue;
            }
            if self.line.len() >= 4096 {
                self.line.clear();
            }
            self.line.push(byte);
            if byte == b'>' && self.line.starts_with(b"<") {
                self.finish(&mut frames);
            }
        }
        Ok(frames)
    }

    fn finish(&mut self, frames: &mut Vec<String>) {
        if !self.line.is_empty() {
            let text = String::from_utf8_lossy(&self.line);
            if !text.trim().is_empty() {
                frames.push(text.trim().to_owned());
            }
            self.line.clear();
        }
    }
}

fn transient(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn query_status(
    serial: &mut dyn SerialPort,
    port: &str,
    next_poll: &mut Instant,
    journal: &mut Journal,
) -> Result<()> {
    let reason = match serial.write(b"?") {
        Ok(1) => {
            *next_poll = Instant::now() + POLL_INTERVAL;
            return Ok(());
        }
        Ok(0) => "aucun octet accepté par le port".into(),
        Err(error) if transient(&error) || error.kind() == io::ErrorKind::WriteZero => {
            error.to_string()
        }
        Ok(bytes) => return Err(anyhow!("{port} · taille d’écriture inattendue : {bytes}")),
        Err(error) => return Err(anyhow!("{port} · requête d’état · {error}")),
    };
    // A missed query is expendable. Let replies and normal command traffic
    // continue, then ask for a fresh position instead of retrying immediately.
    *next_poll = Instant::now() + POLL_RETRY_INTERVAL;
    journal.record(format_args!("POLL différé {port} · {reason}"));
    Ok(())
}

fn status_frame(line: &str) -> bool {
    line.starts_with('<')
        && line.ends_with('>')
        && (line.contains("|MPos:") || line.contains("|WPos:"))
}

fn probe(
    port: &str,
    cmd: &Receiver<String>,
    journal: &mut Journal,
) -> Result<Option<(Box<dyn SerialPort>, FrameReader, String)>> {
    journal.record(format_args!("OPEN {port} baud={BAUD}"));
    let mut serial = serialport::new(port, BAUD)
        .timeout(READ_TIMEOUT)
        .open()
        .map_err(|error| anyhow!("{port} · ouverture du port · {error}"))?;
    let mut frames = FrameReader::default();
    let started = Instant::now();
    let mut next_poll = started;
    while started.elapsed() < CONNECT_TIMEOUT {
        if cmd.try_recv() == Err(TryRecvError::Disconnected) {
            return Ok(None);
        }
        if Instant::now() >= next_poll {
            journal.record("TX ?");
            query_status(&mut *serial, port, &mut next_poll, journal)?;
        }
        let mut status = None;
        for line in frames
            .receive(&mut *serial)
            .map_err(|error| anyhow!("{port} · lecture · {error}"))?
        {
            journal.record(format_args!("RX {line}"));
            if status_frame(&line) {
                status = Some(line);
            }
        }
        if let Some(status) = status {
            return Ok(Some((serial, frames, status)));
        }
    }
    Err(anyhow!("{port} · port ouvert, aucune réponse d’état GRBL"))
}

fn worker(
    port: Option<String>,
    cmd: &Receiver<String>,
    events: &Sender<Event>,
    journal: &mut Journal,
) -> Result<()> {
    let candidates = port.map_or_else(ports, |name| vec![name]);
    if candidates.is_empty() {
        return Err(anyhow!("Aucun port série détecté"));
    }
    let mut failures = Vec::new();
    for port in candidates {
        if events.send(Event::Probing(port.clone())).is_err() {
            return Ok(());
        }
        match probe(&port, cmd, journal) {
            Ok(Some((serial, frames, status))) => {
                journal.record(format_args!("CONNECTED {port}"));
                let _ = events.send(Event::Connected(port.clone()));
                let _ = events.send(Event::Line(status));
                return stream(&port, serial, frames, cmd, events, journal);
            }
            Ok(None) => return Ok(()),
            Err(error) => {
                journal.record(format_args!("PROBE {error}"));
                failures.push(error.to_string());
            }
        }
    }
    Err(anyhow!("{}", failures.join(" / ")))
}

fn stream(
    port: &str,
    mut serial: Box<dyn SerialPort>,
    mut frames: FrameReader,
    cmd: &Receiver<String>,
    events: &Sender<Event>,
    journal: &mut Journal,
) -> Result<()> {
    let mut queue = VecDeque::<(String, bool)>::new();
    let mut pending = None::<(String, bool, Instant)>;
    let mut job_total = 0;
    let mut job_done = 0;
    let mut last_rx = Instant::now();
    let mut next_poll = last_rx + POLL_INTERVAL;
    let mut last_line_tx: Option<Instant> = None;
    let mut idle = false;
    loop {
        loop {
            let command = match cmd.try_recv() {
                Ok(command) => command,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    journal.record("CLOSE interface");
                    return Ok(());
                }
            };
            if matches!(command.as_str(), "\u{18}" | "!" | "~") {
                journal.record(format_args!("RT TX {command:?}"));
                serial
                    .write_all(command.as_bytes())
                    .map_err(|error| anyhow!("{port} · écriture temps réel · {error}"))?;
                if command == "\u{18}" {
                    queue.clear();
                    pending = None;
                    job_total = 0;
                    idle = false;
                }
                continue;
            }

            let is_job = command.starts_with("; CubePCB");
            let lines = command
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty());
            if is_job {
                job_total = lines.clone().count();
                job_done = 0;
                *journal = Journal::open(true);
                journal.record(format_args!(
                    "JOB START {port} baud={BAUD} lines={job_total}"
                ));
            }
            queue.extend(lines.map(|line| (line.to_owned(), is_job)));
        }

        if pending.is_none() {
            if let Some((line, is_job)) = queue.pop_front() {
                journal.record(format_args!("TX {line}"));
                serial
                    .write_all(format!("{line}\n").as_bytes())
                    .map_err(|error| anyhow!("{port} · écriture de {line:?} · {error}"))?;
                let sent_at = Instant::now();
                last_line_tx = Some(sent_at);
                pending = Some((line, is_job, sent_at));
                idle = false;
            }
        }

        for text in frames
            .receive(&mut *serial)
            .map_err(|error| anyhow!("{port} · lecture · {error}"))?
        {
            last_rx = Instant::now();
            journal.record(format_args!("RX {text}"));
            if status_frame(&text) {
                idle = text.starts_with("<Idle|");
            } else if text.eq_ignore_ascii_case("ok") {
                if let Some((_, true, _)) = pending.take() {
                    job_done += 1;
                    let _ = events.send(Event::Progress(job_done, job_total));
                    if job_done == job_total {
                        journal.record("JOB toutes les lignes acquittées");
                    }
                }
            } else if text.starts_with("error:") || text.starts_with("ALARM:") {
                queue.clear();
                pending = None;
                job_total = 0;
            } else if text.starts_with("Grbl ") && (pending.is_some() || !queue.is_empty()) {
                return Err(anyhow!("{port} · GRBL a redémarré pendant l’envoi"));
            }
            let _ = events.send(Event::Line(text));
        }

        if Instant::now() >= next_poll
            && last_line_tx.is_none_or(|sent_at| sent_at.elapsed() >= CONTROL_LINE_GAP)
        {
            query_status(&mut *serial, port, &mut next_poll, journal)?;
        }

        let homing = pending.as_ref().is_some_and(|(line, _, _)| line == "$H");
        let timeout = if homing {
            HOMING_TIMEOUT
        } else {
            SILENCE_TIMEOUT
        };
        if let Some((line, _, sent_at)) = &pending {
            if sent_at.elapsed() >= timeout && (last_rx.elapsed() >= timeout || idle) {
                return Err(anyhow!("{port} · aucun acquittement GRBL pour {line:?}"));
            }
        } else if last_rx.elapsed() >= SILENCE_TIMEOUT {
            return Err(anyhow!("{port} · aucune réponse GRBL depuis 5 s"));
        }
    }
}
