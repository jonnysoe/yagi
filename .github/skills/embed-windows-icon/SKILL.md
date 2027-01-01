---
name: embed-windows-icon
description: Convert any image (SVG, PNG, JPEG, WebP, BMP, etc.) into a Windows .ico file and embed it into a Rust executable binary via build.rs. Use when adding or updating an application icon for a Rust binary on Windows.
---

# Convert Any Image to ICO and Embed into a Windows Rust Binary

Use this workflow to convert a local (or fetched) image into a `.ico` file during the Cargo build and embed it as the primary Windows executable icon resource (`1 ICON`).

## 1. Add Windows Build Dependencies

In `Cargo.toml`, add build dependencies under the Windows target table so non-Windows builds do not pull them in:

```toml
[target.'cfg(target_os = "windows")'.build-dependencies]
embed-resource = "3"
ico = "0.6"
# Include resvg when converting SVG sources:
resvg = { version = "0.49", default-features = false }
# Include image when converting raster formats (JPEG, WebP, BMP, non-256x256 PNG, etc.):
image = { version = "0.25", default-features = false, features = ["png", "jpeg", "webp", "bmp"] }
```

- If the source is **only SVG**, `resvg` + `ico` + `embed-resource` is sufficient.
- If the source is **already a 256×256 PNG**, `ico::IconImage::read_png` works without `image` or `resvg`.
- If the source is **any other raster format** (or needs resizing/aspect-ratio padding to 256×256), use `image` to decode and resize onto a 256×256 RGBA canvas.
- If the source is **already `.ico`**, skip conversion and pass it directly to `embed_ico`.

## 2. Normalize Source Image to a 256×256 RGBA Canvas

Always preserve aspect ratio and center the artwork inside a square `256×256` transparent canvas so non-square images are not stretched:

### SVG (`resvg`)

```rust
fn render_svg_to_rgba(svg_bytes: &[u8], size: u32) -> Vec<u8> {
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(svg_bytes, &options)
        .expect("failed to parse SVG");

    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)
        .expect("failed to allocate icon pixmap");
    let svg_size = tree.size();
    let scale = (size as f32 / svg_size.width()).min(size as f32 / svg_size.height());
    let tx = (size as f32 - svg_size.width() * scale) * 0.5;
    let ty = (size as f32 - svg_size.height() * scale) * 0.5;
    let transform =
        resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);

    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap.take()
}
```

### Raster Formats (`image`: PNG, JPEG, WebP, BMP, etc.)

```rust
fn render_raster_to_rgba(image_path: &Path, size: u32) -> Vec<u8> {
    let img = image::open(image_path).expect("failed to decode source image");
    let resized = img.resize(size, size, image::imageops::FilterType::Lanczos3);

    let mut canvas = image::RgbaImage::new(size, size);
    let x = (size - resized.width()) / 2;
    let y = (size - resized.height()) / 2;
    image::imageops::overlay(&mut canvas, &resized.to_rgba8(), x as i64, y as i64);
    canvas.into_raw()
}
```

*Tip: Dispatch by file extension (`svg` vs raster vs `ico`) in `build.rs` so the same helper handles any image format.*

## 3. Encode `.ico` and Embed with `embed-resource`

Write the generated `.ico` into `target/` (using `CARGO_TARGET_DIR` if set, otherwise `<CARGO_MANIFEST_DIR>/target`) and rebuild it whenever the source image is newer than the `.ico`:

```rust
fn write_ico_from_rgba(rgba: Vec<u8>, size: u32, ico_path: &Path) {
    let icon_image = ico::IconImage::from_rgba_data(size, size, rgba);
    let mut icon_dir = ico::IconDir::new(ico::ResourceType::Icon);
    let entry = ico::IconDirEntry::encode(&icon_image).expect("failed to encode ICO entry");
    icon_dir.add_entry(entry);

    let ico_file = File::create(ico_path).expect("failed to create ICO file");
    icon_dir.write(ico_file).expect("failed to write ICO file");
}

fn embed_ico(ico_path: &Path) {
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is not set"));
    let rc_path = out_dir.join("app-icon.rc");
    // Windows resource scripts expect forward slashes in quoted paths.
    let escaped_ico = ico_path.to_string_lossy().replace('\\', "/");
    fs::write(&rc_path, format!("1 ICON \"{escaped_ico}\"\n"))
        .expect("failed to write Windows resource script");

    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .expect("failed to embed executable icon");
}
```

## 4. Wire `build.rs` Safely

- Emit `println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");`.
- Emit `println!("cargo:rerun-if-changed={}", source_path.display());` and `println!("cargo:rerun-if-changed={}", ico_path.display());`.
- Gate the Windows icon logic behind `#[cfg(target_os = "windows")]` and `if target_os == "windows"`.
- Compare `source_path` and `ico_path` modification times so editing the source image automatically regenerates the `.ico`.

## 5. Verify

1. Build the binary (`cargo build`).
2. Confirm the `.ico` was generated in `target/` and verify the embedded resource on Windows:

```powershell
Add-Type -AssemblyName System.Drawing
$icon = [System.Drawing.Icon]::ExtractAssociatedIcon("target\debug\<binary>.exe")
if ($icon) { "Extracted icon: $($icon.Width)x$($icon.Height)" } else { throw "No icon found" }
```
