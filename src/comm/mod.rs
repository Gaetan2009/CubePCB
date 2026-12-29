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
const RESET_SETTLE: Duration = Duration::from_millis(500);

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
    MotionGate(MotionGate),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MotionGate {
    #[default]
    Ready,
    ResetRequired,
    Resetting,
    HomeRequired,
    Homing,
}

impl MotionGate {
    pub fn allows(self, command: &str) -> bool {
        self == Self::Ready
            || matches!(command, "\u{18}" | "!")
            || (self == Self::HomeRequired && command == "$H")
    }

    pub fn message(self) -> Option<&'static str> {
        match self {
            Self::Ready => None,
            Self::ResetRequired => {
                Some("Alarme GRBL. Vérifie la machine, puis clique sur STOP / Reset.")
            }
            Self::Resetting => Some("Attente du redémarrage GRBL…"),
            Self::HomeRequired => {
                Some("Lance la prise d’origine avec la maison avant de reprendre.")
            }
            Self::Homing => Some("Prise d’origine en cours…"),
        }
    }

    fn set(&mut self, next: Self, events: &Sender<Event>, journal: &mut Journal) {
        if *self != next {
            *self = next;
            journal.record(format_args!("MOTION {next:?}"));
            let _ = events.send(Event::MotionGate(next));
        }
    }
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
    fn receive(&mut self, serial: &mut impl io::Read) -> io::Result<Vec<String>> {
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
    serial: &mut impl Write,
    port: &str,
    next_poll: &mut Instant,
    journal: &mut Journal,
) -> Result<bool> {
    let reason = match serial.write(b"?") {
        Ok(1) => {
            *next_poll = Instant::now() + POLL_INTERVAL;
            return Ok(true);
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
    Ok(false)
}

fn status_frame(line: &str) -> bool {
    line.starts_with('<')
        && line.ends_with('>')
        && (line.contains("|MPos:") || line.contains("|WPos:"))
}

fn requires_reset(line: &str) -> bool {
    line.starts_with("ALARM:") || line.starts_with("[MSG:Reset to continue")
}

fn reports_alarm(line: &str) -> bool {
    line.starts_with("<Alarm|") || line == "<Alarm>"
}

fn homing_prompt(line: &str) -> bool {
    line.starts_with("[MSG:") && line.contains("$H") && line.contains("unlock")
}

fn startup_banner(line: &str) -> bool {
    line.starts_with("Grbl ") || line.starts_with("grblHAL ")
}

struct ConnectedPort<T = Box<dyn SerialPort>> {
    serial: T,
    frames: FrameReader,
    status: String,
    gate: MotionGate,
}

fn probe(
    port: &str,
    cmd: &Receiver<String>,
    journal: &mut Journal,
) -> Result<Option<ConnectedPort>> {
    journal.record(format_args!("OPEN {port} baud={BAUD}"));
    let mut serial = serialport::new(port, BAUD)
        .timeout(READ_TIMEOUT)
        .open()
        .map_err(|error| anyhow!("{port} · ouverture du port · {error}"))?;
    let mut frames = FrameReader::default();
    let started = Instant::now();
    let mut next_poll = started;
    let mut gate = MotionGate::Ready;
    while started.elapsed() < CONNECT_TIMEOUT {
        if cmd.try_recv() == Err(TryRecvError::Disconnected) {
            return Ok(None);
        }
        if Instant::now() >= next_poll {
            journal.record("TX ?");
            query_status(&mut serial, port, &mut next_poll, journal)?;
        }
        let mut status = None;
        for line in frames
            .receive(&mut serial)
            .map_err(|error| anyhow!("{port} · lecture · {error}"))?
        {
            journal.record(format_args!("RX {line}"));
            if requires_reset(&line) {
                gate = MotionGate::ResetRequired;
            } else if gate == MotionGate::Ready && (reports_alarm(&line) || homing_prompt(&line)) {
                gate = MotionGate::HomeRequired;
            }
            if status_frame(&line) {
                status = Some(line);
            }
        }
        if let Some(status) = status {
            return Ok(Some(ConnectedPort {
                serial,
                frames,
                status,
                gate,
            }));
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
            Ok(Some(connection)) => {
                journal.record(format_args!("CONNECTED {port}"));
                let _ = events.send(Event::Connected(port.clone()));
                let _ = events.send(Event::MotionGate(connection.gate));
                let _ = events.send(Event::Line(connection.status.clone()));
                return stream(&port, connection, cmd, events, journal);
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
    connection: ConnectedPort<impl io::Read + Write>,
    cmd: &Receiver<String>,
    events: &Sender<Event>,
    journal: &mut Journal,
) -> Result<()> {
    let ConnectedPort {
        mut serial,
        mut frames,
        mut gate,
        ..
    } = connection;
    let mut queue = VecDeque::<(String, bool)>::new();
    let mut pending = None::<(String, bool, Instant)>;
    let mut job_total = 0;
    let mut job_done = 0;
    let mut last_rx = Instant::now();
    let mut unanswered_polls = 0;
    let mut next_poll = last_rx + POLL_INTERVAL;
    let mut last_line_tx: Option<Instant> = None;
    let mut idle = false;
    let mut reset_at: Option<Instant> = None;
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
            if !gate.allows(&command)
                || (command == "$H" && (pending.is_some() || !queue.is_empty()))
            {
                journal.record(format_args!("BLOCKED {gate:?} · commande ignorée"));
                continue;
            }
            if matches!(command.as_str(), "\u{18}" | "!" | "~") {
                journal.record(format_args!("RT TX {command:?}"));
                serial
                    .write_all(command.as_bytes())
                    .map_err(|error| anyhow!("{port} · écriture temps réel · {error}"))?;
                if command == "\u{18}" {
                    if gate != MotionGate::Ready {
                        gate.set(MotionGate::Resetting, events, journal);
                        reset_at = Some(Instant::now());
                        next_poll = Instant::now() + POLL_INTERVAL;
                    }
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

        for text in frames
            .receive(&mut serial)
            .map_err(|error| anyhow!("{port} · lecture · {error}"))?
        {
            last_rx = Instant::now();
            unanswered_polls = 0;
            journal.record(format_args!("RX {text}"));
            if requires_reset(&text) {
                if text == "ALARM:3" && gate != MotionGate::ResetRequired {
                    // The reset already happened. Wait for GRBL to finish restarting.
                    gate.set(MotionGate::Resetting, events, journal);
                    reset_at = Some(last_rx);
                } else {
                    gate.set(MotionGate::ResetRequired, events, journal);
                    reset_at = None;
                }
                queue.clear();
                pending = None;
                job_total = 0;
            } else if startup_banner(&text) {
                if matches!(gate, MotionGate::ResetRequired | MotionGate::Resetting)
                    || pending.is_some()
                    || !queue.is_empty()
                {
                    gate.set(MotionGate::HomeRequired, events, journal);
                    reset_at = None;
                    queue.clear();
                    pending = None;
                    job_total = 0;
                }
            } else if homing_prompt(&text) || status_frame(&text) || reports_alarm(&text) {
                if status_frame(&text) {
                    idle = text.starts_with("<Idle|");
                    if idle && job_done == job_total {
                        job_total = 0;
                    }
                }
                let reset_settled = reset_at.is_some_and(|at| at.elapsed() >= RESET_SETTLE);
                if gate == MotionGate::Resetting
                    && (homing_prompt(&text) || (reset_settled && (idle || reports_alarm(&text))))
                {
                    gate.set(MotionGate::HomeRequired, events, journal);
                    reset_at = None;
                } else if gate == MotionGate::Ready
                    && (homing_prompt(&text) || reports_alarm(&text))
                {
                    gate.set(MotionGate::HomeRequired, events, journal);
                    queue.clear();
                    pending = None;
                    job_total = 0;
                }
            } else if text.eq_ignore_ascii_case("ok") {
                if let Some((line, is_job, _)) = pending.take() {
                    if line == "$H" {
                        gate.set(MotionGate::Ready, events, journal);
                    }
                    if is_job {
                        job_done += 1;
                        let _ = events.send(Event::Progress(job_done, job_total));
                        if job_done == job_total {
                            journal.record("JOB toutes les lignes acquittées");
                        }
                    }
                }
            } else if text.starts_with("error:") {
                if gate == MotionGate::Homing {
                    gate.set(MotionGate::HomeRequired, events, journal);
                }
                queue.clear();
                pending = None;
                job_total = 0;
            }
            let _ = events.send(Event::Line(text));
        }

        // Process a received alarm before writing the next queued line.
        if pending.is_none() {
            if let Some((line, is_job)) = queue.pop_front() {
                journal.record(format_args!("TX {line}"));
                serial
                    .write_all(format!("{line}\n").as_bytes())
                    .map_err(|error| anyhow!("{port} · écriture de {line:?} · {error}"))?;
                let sent_at = Instant::now();
                last_line_tx = Some(sent_at);
                if line == "$H" {
                    gate.set(MotionGate::Homing, events, journal);
                    queue.clear();
                }
                pending = Some((line, is_job, sent_at));
                idle = false;
            }
        }

        if Instant::now() >= next_poll
            && last_line_tx.is_none_or(|sent_at| sent_at.elapsed() >= CONTROL_LINE_GAP)
            && query_status(&mut serial, port, &mut next_poll, journal)?
        {
            unanswered_polls += 1;
        }

        let homing = pending.as_ref().is_some_and(|(line, _, _)| line == "$H");
        let timeout = if homing {
            HOMING_TIMEOUT
        } else {
            SILENCE_TIMEOUT
        };
        let silent = last_rx.elapsed() >= timeout;
        let failure = match &pending {
            Some((line, _, sent_at)) if sent_at.elapsed() >= timeout && (silent || idle) => {
                Some(if silent {
                    anyhow!("{port} · liaison GRBL silencieuse · ligne non confirmée {line:?}")
                } else {
                    anyhow!("{port} · GRBL Idle sans acquittement pour {line:?}")
                })
            }
            None if silent => Some(anyhow!("{port} · aucune réponse GRBL depuis 5 s")),
            _ => None,
        };
        if let Some(failure) = failure {
            journal.record(format_args!(
                "TIMEOUT dernier RX il y a {} ms · {unanswered_polls} requêtes d’état sans réponse",
                last_rx.elapsed().as_millis()
            ));
            if job_total > 0 {
                journal.record(format_args!(
                    "JOB INTERROMPU {job_done}/{job_total} lignes acquittées"
                ));
                // The controller may already have accepted the last move. Never replay it.
                // Ctrl-X is best effort here: a silent link cannot confirm the stop.
                match serial.write_all(b"\x18") {
                    Ok(()) => journal.record("RT STOP écrit sur le port · arrêt non confirmé"),
                    Err(error) => {
                        journal.record(format_args!("RT STOP écriture impossible · {error}"))
                    }
                }
            }
            return Err(failure);
        }
        if reset_at.is_some_and(|at| at.elapsed() >= SILENCE_TIMEOUT) {
            reset_at = None;
            gate.set(MotionGate::ResetRequired, events, journal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Replay<'a> {
        commands: Option<Sender<String>>,
        steps: std::slice::Iter<'a, (Option<&'a str>, &'a str)>,
        sent: &'a mut Vec<String>,
    }

    impl io::Read for Replay<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some(&(command, reply)) = self.steps.next() else {
                self.commands.take();
                return Ok(0);
            };
            if let Some(command) = command {
                self.commands
                    .as_ref()
                    .unwrap()
                    .send(command.into())
                    .unwrap();
            }
            buf[..reply.len()].copy_from_slice(reply.as_bytes());
            Ok(reply.len())
        }
    }

    impl Write for Replay<'_> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.sent.push(String::from_utf8_lossy(buf).into_owned());
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn reset_during_motion_allows_homing_after_the_unlock_prompt() {
        let steps = [
            (None, ""),
            (Some("\u{18}"), "ok\r\n"),
            (Some("G0 X30"), "ALARM:3\r\n"),
            (
                Some("$H"),
                "[MSG:'$H'|'$X' to unlock]\r\n[MSG:Caution: Unlocked]\r\n",
            ),
            (None, ""),
            (None, "ok\r\n"),
        ];
        let (commands_tx, commands) = mpsc::channel();
        commands_tx.send("G1 X20 F2000".into()).unwrap();
        let (events_tx, _events) = mpsc::channel();
        let mut sent = Vec::new();
        let connection = ConnectedPort {
            serial: Replay {
                commands: Some(commands_tx),
                steps: steps.iter(),
                sent: &mut sent,
            },
            frames: FrameReader::default(),
            status: String::new(),
            gate: MotionGate::Ready,
        };

        stream(
            "COM9",
            connection,
            &commands,
            &events_tx,
            &mut Journal(None),
        )
        .unwrap();

        sent.retain(|line| line != "?");
        assert_eq!(sent, ["G1 X20 F2000\n", "\u{18}", "$H\n"]);
    }

    #[test]
    fn hard_limit_blocks_queued_and_new_motion_until_reset_and_home() {
        let idle = "<Idle|MPos:-12.613,5.800,0.000|Pn:X>\r\n";
        let steps = [
            (None, ""),
            (None, "ok\r\n"),
            (Some("G21 G91\nG0 X2\nG90"), "ok\r\nALARM:1\r\n"),
            (
                Some("$H"),
                "[MSG:Reset to continue]\r\n[MSG:'$H'|'$X' to unlock]\r\n",
            ),
            (Some("\u{18}"), idle),
            (Some("$H"), "Grbl 1.1h ['$' for help]\r\n"),
            (Some("G0 X30"), ""),
            (None, "ok\r\n"),
            (Some("G21"), "<Idle|MPos:0,0,0>\r\n"),
            (None, ""),
            (None, "ok\r\n"),
        ];
        let (commands_tx, commands) = mpsc::channel();
        commands_tx.send("G21 G91\nG0 Y-50.0\nG90".into()).unwrap();
        let (events_tx, events) = mpsc::channel();
        let mut sent = Vec::new();
        let connection = ConnectedPort {
            serial: Replay {
                commands: Some(commands_tx),
                steps: steps.iter(),
                sent: &mut sent,
            },
            frames: FrameReader::default(),
            status: String::new(),
            gate: MotionGate::Ready,
        };

        stream(
            "COM9",
            connection,
            &commands,
            &events_tx,
            &mut Journal(None),
        )
        .unwrap();

        sent.retain(|line| line != "?");
        assert_eq!(
            sent,
            ["G21 G91\n", "G0 Y-50.0\n", "\u{18}", "$H\n", "G21\n"]
        );
        let gates: Vec<_> = events
            .try_iter()
            .filter_map(|event| match event {
                Event::MotionGate(gate) => Some(gate),
                _ => None,
            })
            .collect();
        assert_eq!(
            gates,
            [
                MotionGate::ResetRequired,
                MotionGate::Resetting,
                MotionGate::HomeRequired,
                MotionGate::Homing,
                MotionGate::Ready
            ]
        );
    }
}
