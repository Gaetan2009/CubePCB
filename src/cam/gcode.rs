use super::toolpath::{Move, Settings};
pub fn generate(moves: &[Move], s: &Settings) -> String {
    let mut g = String::from(
        "; CubePCB - vérifier cadrage, ventilation et protection\nM5 S0\nG21\nG90\nG94\n",
    );
    for _ in 0..s.passes.max(1) {
        g.push_str(if s.dynamic { "M4 S0\n" } else { "M3 S0\n" });
        for m in moves {
            if m.laser {
                g.push_str(&format!(
                    "G1 X{:.3} Y{:.3} S{} F{:.0}\n",
                    m.x, m.y, s.power, s.feed
                ));
            } else {
                g.push_str(&format!(
                    "M5\nG0 X{:.3} Y{:.3}\n{} S{}\n",
                    m.x,
                    m.y,
                    if s.dynamic { "M4" } else { "M3" },
                    s.power
                ));
            }
        }
    }
    g.push_str("M5\n");
    g
}
