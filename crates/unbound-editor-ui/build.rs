//! Compile the SVG sources into a tintable atlas. No parsing or rasterization in the editor.
use resvg::{tiny_skia, usvg};
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=icons");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut files: Vec<_> = fs::read_dir("icons")
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|s| s == "svg"))
        .collect();
    files.sort();
    let mut variants = String::new();
    // Eight icons per row. Two transparent pixels between sizes prevent linear filtering bleed.
    let width = 8 * 120;
    let mut regions = Vec::new();
    let height = files.len().div_ceil(8) * 66;
    let mut atlas = vec![0u8; width * height];
    for (i, path) in files.iter().enumerate() {
        let name = path.file_stem().unwrap().to_str().unwrap();
        variants.push_str(&format!("{name},\n"));
        let tree = usvg::Tree::from_data(
            &fs::read(path).unwrap(),
            &Default::default(),
            &Default::default(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(tree.size().width(), 16.0);
        assert_eq!(tree.size().height(), 16.0);
        let sizes = [(1, 16), (19, 32), (53, 64)]
            .map(|(offset, size)| (i % 8 * 120 + offset, i / 8 * 66 + 1, size));
        regions.push(sizes);
        for (x, top, size) in sizes {
            let mut pix = tiny_skia::Pixmap::new(size, size).unwrap();
            let scale = size as f32 / 16.;
            resvg::render(
                &tree,
                tiny_skia::Transform::from_scale(scale, scale),
                &mut pix.as_mut(),
            );
            assert!(
                pix.pixels().iter().any(|p| p.alpha() > 0),
                "empty icon {name}"
            );
            for (y, row) in pix.pixels().chunks(size as usize).enumerate() {
                let start = (top + y) * width + x;
                for (j, pixel) in row.iter().enumerate() {
                    atlas[start + j] = pixel.alpha();
                }
            }
        }
    }
    fs::write(out.join("icons.alpha"), atlas).unwrap();
    let bindings = format!(
        "#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum IconKind {{ {variants} }}
         const ATLAS_SIZE:[usize;2]=[{width},{height}];
         const REGIONS:&[[(usize,usize,u32);3]]=&{regions:?};"
    );
    fs::write(out.join("icons.rs"), bindings).unwrap();
}
