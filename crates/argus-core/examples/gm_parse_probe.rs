//! Temporary: what reading .gitmodules costs.
use gix::config::parse::{EventRef, Events};
use std::time::{Duration, Instant};
fn best(f: &mut dyn FnMut() -> usize) -> (Duration, Duration, usize) {
    let mut b = Duration::MAX;
    let mut w = Duration::ZERO;
    let mut n = 0;
    for _ in 0..9 {
        let t = Instant::now();
        n = f();
        let e = t.elapsed();
        b = b.min(e);
        w = w.max(e);
    }
    (b, w, n)
}
fn keep(e: EventRef<'_>) -> bool {
    !matches!(
        e,
        EventRef::Whitespace(_) | EventRef::Newline(_) | EventRef::Comment { .. }
    )
}
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(format!("{dir}/.gitmodules")).unwrap();
    let (b, w, n) = best(&mut || std::fs::read(format!("{dir}/.gitmodules")).unwrap().len());
    println!("read file:               best {b:?} worst {w:?} ({n})");
    let (b, w, n) = best(&mut || Events::from_bytes(&bytes, None).unwrap().iter().count());
    println!("Events::from_bytes:      best {b:?} worst {w:?} ({n} events)");
    let (b, w, n) = best(&mut || {
        Events::from_bytes(&bytes, Some(keep))
            .unwrap()
            .iter()
            .count()
    });
    println!("  filtered:              best {b:?} worst {w:?} ({n} events)");
}
