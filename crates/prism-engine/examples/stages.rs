//! Where the time goes when a page opens. Every address is opened once to
//! fetch its files, then again and again with them kept.
use std::sync::Arc;
use std::time::Instant;

fn main() {
    let net = prism_net::Fetcher::new();
    let shaper = Arc::new(prism_text::TextShaper::default());
    for address in std::env::args().skip(1) {
        let url = prism_net::typed(&address).expect("an address");
        for beams in [false, true] {
            let mut best = [f64::MAX; 5];
            for _ in 0..3 {
                let parts = prism_engine::Parts {
                    shaper: shaper.clone(),
                    beams,
                    script: Some(prism_engine::glow()),
                };
                let mut engine = prism_engine::Engine::new(parts, [1134.0, 840.0]);
                let mut at = Instant::now();
                let mut lap = |i: usize| {
                    best[i] = best[i].min(at.elapsed().as_secs_f64() * 1000.0);
                    at = Instant::now();
                };
                if engine.open(&net, &url).is_err() {
                    break;
                }
                lap(0);
                engine.frame();
                lap(1);
                engine.load_pictures(&net);
                lap(2);
                let shown = engine.frame();
                lap(3);
                engine.resize([1100.0, 840.0]);
                engine.frame();
                lap(4);
                // Styled from scratch, the page must look the same.
                engine.resize([1134.0, 840.0]);
                let whole = engine.frame();
                if shown != whole {
                    println!("{address}: a quick restyle came out different");
                }
            }
            let [open, frame, pictures, again, resize] = best;
            println!(
                "{address:.50} beams {beams}: open {open:.0}, first frame {frame:.0}, \
                 pictures {pictures:.0}, frame {again:.0}, resized {resize:.0} ms"
            );
        }
    }
}
