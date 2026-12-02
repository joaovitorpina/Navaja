//! `cargo xtask icons`: regenerate every file under `app/src-tauri/icons/`
//! from the master SVGs in `assets/brand/` (GUIDELINES.md, "The mark" and
//! "Tray icons"). PNG, ICO and ICNS files are never edited by hand.
//!
//! Each SVG goes through `tauri icon` (the app's `@tauri-apps/cli`) into a
//! scratch folder under `target/`, and only the files listed in [`OUTPUTS`]
//! are copied into `icons/`. Anything else there is removed, so the folder
//! holds exactly what this command makes.
//!
//! - `navaja.svg`: the bundle icons `tauri.conf.json`'s `bundle.icon` lists,
//!   plus `icon.png`. `tauri icon` writes the ICNS entries in a different
//!   order on each run, so they are sorted by type, which keeps a second run
//!   byte-identical.
//! - `tray-template.svg`: the macOS template tray icon at 18 pt, @1x and @2x.
//!   It must be black plus alpha, so the command fails on any pixel with a
//!   colour channel above zero.
//! - `tray-color.svg`: the Linux tray PNGs (22, 24 and 32 px), and the
//!   Windows tray `.ico`, which holds a PNG at each small-icon size Windows
//!   draws from 100 to 300 % (16 to 48 px). `tray.rs` picks the entry for the
//!   display's scale.
//!
//! Run it after a brand SVG changes, and commit what it writes.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use crate::licenses::run_pnpm;
use crate::util::root;

/// Every file this command writes, relative to `app/src-tauri/icons/`.
pub const OUTPUTS: &[&str] = &[
    "32x32.png",
    "128x128.png",
    "128x128@2x.png",
    "icon.icns",
    "icon.ico",
    "icon.png",
    "tray/template.png",
    "tray/template@2x.png",
    "tray/color-22.png",
    "tray/color-24.png",
    "tray/color-32.png",
    "tray/color.ico",
];

/// The app icon files copied as `tauri icon` writes them, or, for the ICNS,
/// with its entries sorted.
const APP_FILES: &[&str] = &[
    "32x32.png",
    "128x128.png",
    "128x128@2x.png",
    "icon.icns",
    "icon.ico",
    "icon.png",
];

/// macOS template tray icon: 18 pt at @1x and @2x.
const TEMPLATE_SIZES: &[(u32, &str)] = &[(18, "tray/template.png"), (36, "tray/template@2x.png")];

/// Linux tray PNGs (GUIDELINES.md).
const LINUX_SIZES: &[(u32, &str)] = &[
    (22, "tray/color-22.png"),
    (24, "tray/color-24.png"),
    (32, "tray/color-32.png"),
];

/// The Windows tray `.ico`: the small-icon size at 100, 125, 150, 175, 200,
/// 250 and 300 % (16 px times the scale). GUIDELINES.md lists 16-48 px, and
/// spikes.md S2.3 adds 28 px for 175 %.
const ICO_SIZES: &[u32] = &[16, 20, 24, 28, 32, 40, 48];

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

pub fn run() -> Result<()> {
    let root = root();
    let brand = root.join("assets/brand");
    let icons = root.join("app/src-tauri/icons");
    let scratch = root.join("target/xtask-icons");
    if scratch.exists() {
        fs::remove_dir_all(&scratch).with_context(|| format!("clearing {}", scratch.display()))?;
    }

    let app = scratch.join("app");
    tauri_icon(&root, &brand.join("navaja.svg"), &app, &[])?;
    let mut written: Vec<(&str, Vec<u8>)> = Vec::new();
    for name in APP_FILES {
        let bytes = read(&app.join(name))?;
        let bytes = if name.ends_with(".icns") {
            icns_sorted(&bytes).with_context(|| format!("sorting {name}"))?
        } else {
            bytes
        };
        written.push((name, bytes));
    }

    let template = scratch.join("template");
    let sizes: Vec<u32> = TEMPLATE_SIZES.iter().map(|(size, _)| *size).collect();
    tauri_icon(&root, &brand.join("tray-template.svg"), &template, &sizes)?;
    for (size, name) in TEMPLATE_SIZES {
        let bytes = read(&template.join(format!("{size}x{size}.png")))?;
        let problems = template_problems(&bytes)?;
        ensure!(
            problems.is_empty(),
            "{name} from tray-template.svg is not black plus alpha: {}",
            problems.join("; ")
        );
        written.push((name, bytes));
    }

    let color = scratch.join("color");
    let mut sizes: Vec<u32> = LINUX_SIZES.iter().map(|(size, _)| *size).collect();
    sizes.extend(ICO_SIZES);
    sizes.sort_unstable();
    sizes.dedup();
    tauri_icon(&root, &brand.join("tray-color.svg"), &color, &sizes)?;
    for (size, name) in LINUX_SIZES {
        written.push((name, read(&color.join(format!("{size}x{size}.png")))?));
    }
    let entries = ICO_SIZES
        .iter()
        .map(|size| read(&color.join(format!("{size}x{size}.png"))))
        .collect::<Result<Vec<_>>>()?;
    written.push(("tray/color.ico", ico_from_pngs(&entries)?));

    debug_assert_eq!(
        written.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        OUTPUTS
    );
    for (name, bytes) in &written {
        let path = icons.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
            fs::write(&path, bytes).with_context(|| format!("writing {}", path.display()))?;
            println!("wrote   icons/{name}");
        } else {
            println!("same    icons/{name}");
        }
    }
    for stale in stale_files(&icons)? {
        fs::remove_file(icons.join(&stale))?;
        println!("removed icons/{stale}");
    }
    remove_empty_dirs(&icons)?;
    fs::remove_dir_all(&scratch).ok();
    println!("icons: ok ({} files)", OUTPUTS.len());
    Ok(())
}

/// Runs `pnpm tauri icon <svg> --output <out> [--png <size>]…` in `app/`.
fn tauri_icon(root: &Path, svg: &Path, out: &Path, png_sizes: &[u32]) -> Result<()> {
    let svg = svg.to_str().context("brand SVG path is not UTF-8")?;
    let out = out.to_str().context("scratch path is not UTF-8")?;
    let sizes: Vec<String> = png_sizes.iter().map(u32::to_string).collect();
    let mut args = vec!["tauri", "icon", svg, "--output", out];
    for size in &sizes {
        args.extend(["--png", size]);
    }
    let output = run_pnpm(&root.join("app"), &args)?;
    if !output.status.success() {
        bail!(
            "pnpm {} failed ({}); run `pnpm install --frozen-lockfile` first:\n{}{}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("reading {}", path.display()))
}

/// Files under `icons` that this command does not write, relative and with
/// forward slashes, sorted.
fn stale_files(icons: &Path) -> Result<Vec<String>> {
    let mut stale = Vec::new();
    let mut dirs: Vec<PathBuf> = vec![icons.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("listing {}", dir.display()))? {
            let path = entry?.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(icons)?
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if !OUTPUTS.contains(&relative.as_str()) {
                stale.push(relative);
            }
        }
    }
    stale.sort();
    Ok(stale)
}

/// Removes empty folders under `dir`, deepest first, but not `dir` itself.
fn remove_empty_dirs(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            remove_empty_dirs(&path)?;
            if fs::read_dir(&path)?.next().is_none() {
                fs::remove_dir(&path)?;
            }
        }
    }
    Ok(())
}

/// Width and height from a PNG's IHDR chunk.
fn png_size(png: &[u8]) -> Result<(u32, u32)> {
    ensure!(
        png.len() >= 24 && png.starts_with(PNG_SIGNATURE) && &png[12..16] == b"IHDR",
        "not a PNG"
    );
    let width = u32::from_be_bytes(png[16..20].try_into()?);
    let height = u32::from_be_bytes(png[20..24].try_into()?);
    Ok((width, height))
}

/// An `.ico` holding each PNG as is, smallest first. Windows Vista and later
/// read PNG entries, and the app's `tray.rs` decodes them with Tauri's PNG
/// support. Sizes up to 256 px; 256 is written as 0, as the format says.
fn ico_from_pngs(pngs: &[Vec<u8>]) -> Result<Vec<u8>> {
    let mut sized = pngs
        .iter()
        .map(|png| Ok((png_size(png)?, png)))
        .collect::<Result<Vec<_>>>()?;
    sized.sort_by_key(|((width, _), _)| *width);
    let count = u16::try_from(sized.len()).context("too many icon entries")?;
    let mut offset = 6 + 16 * u32::from(count);
    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes()); // reserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    ico.extend_from_slice(&count.to_le_bytes());
    for ((width, height), png) in &sized {
        ensure!(
            (1..=256).contains(width) && (1..=256).contains(height),
            "an icon entry must be 1-256 px, not {width} × {height}"
        );
        let length = u32::try_from(png.len()).context("icon entry too large")?;
        ico.push(u8::try_from(*width % 256)?);
        ico.push(u8::try_from(*height % 256)?);
        ico.push(0); // palette colours
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        ico.extend_from_slice(&length.to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset = offset.checked_add(length).context("icon file too large")?;
    }
    for (_, png) in &sized {
        ico.extend_from_slice(png);
    }
    Ok(ico)
}

/// The same ICNS with its entries in type order. `tauri icon` writes them
/// in a different order on each run (they come out of a hash map), which
/// would change the file every time.
fn icns_sorted(icns: &[u8]) -> Result<Vec<u8>> {
    ensure!(icns.len() >= 8 && &icns[..4] == b"icns", "not an ICNS file");
    let total = usize::try_from(u32::from_be_bytes(icns[4..8].try_into()?))?;
    ensure!(
        total == icns.len(),
        "ICNS length {total} != file size {}",
        icns.len()
    );
    let mut entries: Vec<&[u8]> = Vec::new();
    let mut at = 8;
    while at < icns.len() {
        ensure!(at + 8 <= icns.len(), "truncated ICNS entry header at {at}");
        let length = usize::try_from(u32::from_be_bytes(icns[at + 4..at + 8].try_into()?))?;
        ensure!(
            length >= 8 && at + length <= icns.len(),
            "bad ICNS entry length {length} at {at}"
        );
        entries.push(&icns[at..at + length]);
        at += length;
    }
    entries.sort_by(|a, b| a[..4].cmp(&b[..4]));
    let mut sorted = icns[..8].to_vec();
    for entry in entries {
        sorted.extend_from_slice(entry);
    }
    Ok(sorted)
}

/// What keeps a PNG from being a template image: any pixel whose red, green
/// or blue channel is above zero, or a format other than 8-bit RGBA.
fn template_problems(png: &[u8]) -> Result<Vec<String>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info()?;
    let mut buffer = vec![0; reader.output_buffer_size().context("PNG too large")?];
    let frame = reader.next_frame(&mut buffer)?;
    if frame.color_type != png::ColorType::Rgba || frame.bit_depth != png::BitDepth::Eight {
        return Ok(vec![format!(
            "expected 8-bit RGBA, got {:?} at {:?}",
            frame.color_type, frame.bit_depth
        )]);
    }
    let coloured = buffer[..frame.buffer_size()]
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|[red, green, blue, _]| [red, green, blue].iter().any(|&&channel| channel != 0))
        .count();
    Ok(if coloured == 0 {
        Vec::new()
    } else {
        vec![format!(
            "{coloured} pixel(s) with a colour channel above zero"
        )]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `width` × `height` 8-bit RGBA PNG filled with `pixel`.
    fn png(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..width * height).flat_map(|_| pixel).collect();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    /// The ICO's directory as (width, height, data) per entry.
    fn ico_entries(ico: &[u8]) -> Vec<(u32, u32, &[u8])> {
        let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
        (0..count)
            .map(|i| {
                let e = &ico[6 + 16 * i..6 + 16 * (i + 1)];
                let size = |b: u8| if b == 0 { 256 } else { u32::from(b) };
                let length = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
                let offset = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
                (size(e[0]), size(e[1]), &ico[offset..offset + length])
            })
            .collect()
    }

    #[test]
    fn ico_holds_each_png_smallest_first() {
        let pngs = vec![
            png(32, 32, [1, 2, 3, 255]),
            png(16, 16, [4, 5, 6, 255]),
            png(256, 256, [0; 4]),
        ];
        let ico = ico_from_pngs(&pngs).unwrap();
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        let entries = ico_entries(&ico);
        assert_eq!(
            entries.iter().map(|(w, h, _)| (*w, *h)).collect::<Vec<_>>(),
            [(16, 16), (32, 32), (256, 256)]
        );
        assert_eq!(entries[0].2, pngs[1].as_slice());
        assert_eq!(entries[1].2, pngs[0].as_slice());
        assert_eq!(entries[2].2, pngs[2].as_slice());
    }

    #[test]
    fn ico_refuses_what_is_not_a_png_or_too_large() {
        assert!(ico_from_pngs(&[b"not a png at all, not even close".to_vec()]).is_err());
        assert!(ico_from_pngs(&[png(257, 1, [0; 4])]).is_err());
    }

    #[test]
    fn icns_entries_are_sorted_by_type() {
        let entry = |kind: &[u8; 4], body: &[u8]| {
            let mut e = kind.to_vec();
            e.extend_from_slice(&u32::try_from(8 + body.len()).unwrap().to_be_bytes());
            e.extend_from_slice(body);
            e
        };
        let build = |entries: &[Vec<u8>]| {
            let body: Vec<u8> = entries.concat();
            let mut icns = b"icns".to_vec();
            icns.extend_from_slice(&u32::try_from(8 + body.len()).unwrap().to_be_bytes());
            icns.extend_from_slice(&body);
            icns
        };
        let (a, b, c) = (
            entry(b"ic10", b"x"),
            entry(b"ic07", b"yy"),
            entry(b"is32", b""),
        );
        let shuffled = build(&[a.clone(), c.clone(), b.clone()]);
        let sorted = build(&[b, a, c]);
        assert_eq!(icns_sorted(&shuffled).unwrap(), sorted);
        assert_eq!(icns_sorted(&sorted).unwrap(), sorted);
    }

    #[test]
    fn icns_refuses_a_bad_length() {
        let mut icns = b"icns".to_vec();
        icns.extend_from_slice(&20u32.to_be_bytes());
        icns.extend_from_slice(b"ic10");
        icns.extend_from_slice(&99u32.to_be_bytes());
        icns.extend_from_slice(&[0; 4]);
        assert!(icns_sorted(&icns).is_err());
        assert!(icns_sorted(b"nope").is_err());
    }

    #[test]
    fn template_must_be_black_plus_alpha() {
        assert!(
            template_problems(&png(4, 4, [0, 0, 0, 200]))
                .unwrap()
                .is_empty()
        );
        assert!(
            template_problems(&png(4, 4, [0, 0, 0, 0]))
                .unwrap()
                .is_empty()
        );
        let problems = template_problems(&png(4, 4, [0, 1, 0, 255])).unwrap();
        assert_eq!(problems, ["16 pixel(s) with a colour channel above zero"]);
    }

    fn icons_dir() -> PathBuf {
        root().join("app/src-tauri/icons")
    }

    #[test]
    fn bundle_icons_are_all_generated() {
        let config: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(root().join("app/src-tauri/tauri.conf.json")).unwrap(),
        )
        .unwrap();
        let listed = config["bundle"]["icon"].as_array().unwrap();
        assert!(!listed.is_empty());
        for path in listed {
            let path = path.as_str().unwrap();
            let name = path.strip_prefix("icons/").unwrap_or(path);
            assert!(
                OUTPUTS.contains(&name),
                "bundle.icon lists {path}, which xtask icons does not make"
            );
        }
    }

    #[test]
    fn tray_loads_only_generated_icons() {
        let tray = fs::read_to_string(root().join("app/src-tauri/src/tray.rs")).unwrap();
        let included: Vec<&str> = tray
            .split("include_bytes!(\"../icons/")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect();
        assert!(!included.is_empty(), "tray.rs includes no icon");
        for name in included {
            assert!(
                OUTPUTS.contains(&name),
                "tray.rs loads icons/{name}, which xtask icons does not make"
            );
        }
    }

    #[test]
    fn committed_icons_are_exactly_the_outputs() {
        assert_eq!(stale_files(&icons_dir()).unwrap(), Vec::<String>::new());
        for name in OUTPUTS {
            assert!(
                icons_dir().join(name).is_file(),
                "icons/{name} is missing: run cargo xtask icons"
            );
        }
    }

    #[test]
    fn committed_tray_icons_have_their_sizes() {
        for (size, name) in TEMPLATE_SIZES.iter().chain(LINUX_SIZES) {
            let bytes = fs::read(icons_dir().join(name)).unwrap();
            assert_eq!(png_size(&bytes).unwrap(), (*size, *size), "{name}");
        }
        for (_, name) in TEMPLATE_SIZES {
            let bytes = fs::read(icons_dir().join(name)).unwrap();
            assert!(template_problems(&bytes).unwrap().is_empty(), "{name}");
        }
        let ico = fs::read(icons_dir().join("tray/color.ico")).unwrap();
        let entries = ico_entries(&ico);
        assert_eq!(
            entries.iter().map(|(w, _, _)| *w).collect::<Vec<_>>(),
            ICO_SIZES
        );
        for (width, height, data) in entries {
            assert_eq!(png_size(data).unwrap(), (width, height));
        }
    }
}
