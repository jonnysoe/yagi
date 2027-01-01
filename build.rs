use std::env;

fn main() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_else(|_| "unknown".to_string());
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");

    #[cfg(target_os = "windows")]
    if target_os == "windows" {
        windows_icon::prepare_and_embed();
    }
}

#[cfg(target_os = "windows")]
mod windows_icon {
    use std::env;
    use std::fs::{self, File};
    use std::io::BufReader;
    use std::path::{Path, PathBuf};

    const ICON_SIZE: u32 = 256;

    pub fn prepare_and_embed() {
        let manifest_dir =
            PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is not set"));
        let svg_path = manifest_dir.join("yagi.svg");
        println!("cargo:rerun-if-changed={}", svg_path.display());

        let target_dir = target_dir(&manifest_dir);
        fs::create_dir_all(&target_dir).expect("failed to create target directory");

        let png_path = target_dir.join("yagi.png");
        let ico_path = target_dir.join("yagi.ico");
        println!("cargo:rerun-if-changed={}", ico_path.display());

        if needs_rebuild(&svg_path, &ico_path) {
            let svg_bytes = fs::read(&svg_path).expect("failed to read yagi.svg");
            render_svg_to_png(&svg_bytes, &png_path);
            convert_png_to_ico(&png_path, &ico_path);
        }

        embed_ico(&ico_path);
    }

    fn target_dir(manifest_dir: &Path) -> PathBuf {
        if let Some(dir) = env::var_os("CARGO_TARGET_DIR") {
            return PathBuf::from(dir);
        }
        manifest_dir.join("target")
    }

    fn needs_rebuild(svg_path: &Path, ico_path: &Path) -> bool {
        let Ok(ico_meta) = fs::metadata(ico_path) else {
            return true;
        };
        let Ok(svg_meta) = fs::metadata(svg_path) else {
            return true;
        };
        match (svg_meta.modified(), ico_meta.modified()) {
            (Ok(svg_mtime), Ok(ico_mtime)) => svg_mtime > ico_mtime,
            _ => true,
        }
    }

    fn render_svg_to_png(svg_bytes: &[u8], png_path: &Path) {
        let options = resvg::usvg::Options::default();
        let tree =
            resvg::usvg::Tree::from_data(svg_bytes, &options).expect("failed to parse yagi.svg");

        let mut pixmap = resvg::tiny_skia::Pixmap::new(ICON_SIZE, ICON_SIZE)
            .expect("failed to allocate icon pixmap");
        let size = tree.size();
        let scale = (ICON_SIZE as f32 / size.width()).min(ICON_SIZE as f32 / size.height());
        let tx = (ICON_SIZE as f32 - size.width() * scale) * 0.5;
        let ty = (ICON_SIZE as f32 - size.height() * scale) * 0.5;
        let transform =
            resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);

        resvg::render(&tree, transform, &mut pixmap.as_mut());
        pixmap
            .save_png(png_path)
            .expect("failed to write yagi.png into target directory");
    }

    fn convert_png_to_ico(png_path: &Path, ico_path: &Path) {
        let png_file = BufReader::new(File::open(png_path).expect("failed to open yagi.png"));
        let image = ico::IconImage::read_png(png_file).expect("failed to decode yagi.png");

        let mut icon_dir = ico::IconDir::new(ico::ResourceType::Icon);
        let entry = ico::IconDirEntry::encode(&image).expect("failed to encode ICO entry");
        icon_dir.add_entry(entry);

        let ico_file = File::create(ico_path).expect("failed to create yagi.ico");
        icon_dir
            .write(ico_file)
            .expect("failed to write yagi.ico");
    }

    fn embed_ico(ico_path: &Path) {
        let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is not set"));
        let rc_path = out_dir.join("yagi-icon.rc");
        let escaped_ico = ico_path.to_string_lossy().replace('\\', "/");
        fs::write(&rc_path, format!("1 ICON \"{escaped_ico}\"\n"))
            .expect("failed to write Windows resource script");

        embed_resource::compile(&rc_path, embed_resource::NONE)
            .manifest_optional()
            .expect("failed to embed executable icon");
    }
}
