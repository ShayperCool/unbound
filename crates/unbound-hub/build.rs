//! Keep vector sources out of the runtime and use one texture for the toolbar.
use resvg::{tiny_skia, usvg};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn raster(path: &Path, size: u32) -> tiny_skia::Pixmap {
    // Keep the brand transparent over both Hub themes.
    let svg = fs::read_to_string(path)
        .unwrap()
        .replace(r##"<rect width="1024" height="1024" fill="#000"/>"##, "");
    let tree =
        usvg::Tree::from_data(svg.as_bytes(), &Default::default(), &Default::default()).unwrap();
    let mut pixels = tiny_skia::Pixmap::new(size, size).unwrap();
    let scale = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixels.as_mut(),
    );
    pixels
}

fn main() {
    println!("cargo:rerun-if-changed=icons");
    println!("cargo:rerun-if-changed=../../assets/icon.svg");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let brand = raster(Path::new("../../assets/icon.svg"), 128);
    let bytes: Vec<_> = brand
        .pixels()
        .iter()
        .flat_map(|p| {
            let p = p.demultiply();
            [p.red(), p.green(), p.blue(), p.alpha()]
        })
        .collect();
    fs::write(out.join("brand.rgba"), bytes).unwrap();
    let mut files = fs::read_dir("icons")
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|s| s == "svg"))
        .collect::<Vec<_>>();
    files.sort();
    let mut variants = String::new();
    let mut atlas = Vec::new();
    for icon in &files {
        variants.push_str(icon.file_stem().unwrap().to_str().unwrap());
        variants.push(',');
        atlas.extend_from_slice(raster(icon, 48).data());
    }
    fs::write(out.join("atlas.rgba"), atlas).unwrap();
    let variant_count = files.len();
    fs::write(out.join("icons.rs"), format!(
        "#[derive(Clone,Copy)] pub enum Icon {{ {variants} }} const COUNT:usize={variant_count};"
    )).unwrap();
}
