//! where FILE: reads addresses, and says for each one which functions and which line it belongs to. For tests.
use debug::image::Image;
use std::io::BufRead;
use std::path::Path;

fn main() {
    let path = std::env::args().nth(1).expect("usage: where FILE");
    let image = Image::open(Path::new(&path), Path::new(&path)).unwrap();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(addr) = u64::from_str_radix(line.trim(), 16) else { continue };
        let names: Vec<&str> = image.lines.functions_at(addr).iter().map(|f| &*f.name).collect();
        let place = image.lines.line_at(addr).map_or("?".into(), |l| {
            format!(
                "{}:{}",
                image.lines.file(l.file).and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy(),
                l.line
            )
        });
        println!("{addr:x} {place} {}", names.join("<"));
    }
}
