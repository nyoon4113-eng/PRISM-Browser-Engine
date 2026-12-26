use std::sync::Arc;
fn main() {
    let u = std::env::args().nth(1).unwrap();
    let net = prism_net::Fetcher::new();
    let mut e = prism_engine::Engine::new(
        prism_engine::Parts {
            shaper: Arc::new(prism_text::TextShaper::default()),
            beams: false,
            script: Some(prism_engine::glow()),
        },
        [1134., 840.],
    );
    e.open(&net, &prism_net::typed(&u).unwrap()).unwrap();
    for l in e.take_console() {
        println!("CON {}", &l[..l.len().min(300)]);
    }
    for s in std::env::args().skip(2) {
        let _ = e.run_script(&s);
        for l in e.take_console() {
            println!("> {l}");
        }
    }
}
