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
    // Pack each raster size in rows with a one-pixel gutter on every side.
    // The small sizes cover toolbar and tree icons at both 1x and 2x.
    let sizes = [
        10usize, 11, 12, 13, 14, 15, 16, 17, 18, 20, 21, 22, 24, 26, 28, 30, 32, 34, 36, 40, 42,
        44, 48, 52, 64, 88, 96,
    ];
    let width = 2048;
    let mut height = 0;
    let rows = sizes.map(|size| {
        let stride = size + 2;
        let columns = width / stride;
        let start = height;
        height += files.len().div_ceil(columns) * stride;
        (start, columns, stride)
    });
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
        for (&size, (start, columns, stride)) in sizes.iter().zip(rows) {
            let x = (i % columns) * stride + 1;
            let top = start + (i / columns) * stride + 1;
            let mut pix = tiny_skia::Pixmap::new(size as u32, size as u32).unwrap();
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
            for (y, row) in pix.pixels().chunks(size).enumerate() {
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
         const ICON_SIZES:&[usize]=&{sizes:?};
         const ICON_ROWS:&[(usize,usize,usize)]=&{rows:?};"
    );
    fs::write(out.join("icons.rs"), bindings).unwrap();
}
