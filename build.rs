//! Windows: embeds the bell icon (drawn by src/icon.rs) and version info into the exe; the .ico is
//! also used for the toast notifications. With SNOW_BELL_WEBVIEW_DIR set to a directory holding
//! snow-bell-webview.exe and WebView2Loader.dll, both are embedded (see src/webview.rs);
//! without it the exe signs in with Firefox only.

#[allow(dead_code)]
#[path = "src/icon.rs"]
mod icon;

use std::io::Write;
use std::path::PathBuf;

/// .ico with uncompressed 32-bit BGRA images.
fn ico(sizes: &[i32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&s| {
            let i = icon::bell_icon(s, false);
            let n = s as usize;
            let mut b = Vec::new();
            // BITMAPINFOHEADER; height counts the XOR and the AND mask.
            for v in [40u32, s as u32, (s * 2) as u32] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend_from_slice(&1u16.to_le_bytes());
            b.extend_from_slice(&32u16.to_le_bytes());
            b.extend_from_slice(&[0u8; 24]);
            for y in (0..n).rev() {
                for x in 0..n {
                    let p = &i.data[(y * n + x) * 4..][..4]; // ARGB
                    b.extend_from_slice(&[p[3], p[2], p[1], p[0]]);
                }
            }
            b.extend(std::iter::repeat(0u8).take(n.div_ceil(32) * 4 * n));
            b
        })
        .collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len();
    for (&s, img) in sizes.iter().zip(&images) {
        let d = if s >= 256 { 0 } else { s as u8 };
        out.extend_from_slice(&[d, d, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += img.len();
    }
    for img in images {
        out.extend_from_slice(&img);
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed=SNOW_BELL_WEBVIEW_DIR");
    let webview = std::env::var_os("SNOW_BELL_WEBVIEW_DIR").map(PathBuf::from);
    for name in ["snow-bell-webview.exe", "WebView2Loader.dll"] {
        let data = match &webview {
            Some(dir) => {
                println!("cargo:rerun-if-changed={}", dir.join(name).display());
                std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{}: {e}", dir.join(name).display()))
            }
            None => Vec::new(),
        };
        std::fs::write(out.join(name), data).unwrap();
    }
    std::fs::write(out.join("snow-bell.ico"), ico(&[16, 24, 32, 48, 64, 256])).unwrap();
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let nums: Vec<&str> = version.split('.').collect();
    let rc = out.join("snow-bell.rc");
    let mut f = std::fs::File::create(&rc).unwrap();
    write!(
        f,
        r#"1 ICON "snow-bell.ico"
1 VERSIONINFO
FILEVERSION {0},{1},{2},0
PRODUCTVERSION {0},{1},{2},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "StofflHD and Claude"
      VALUE "FileDescription", "ServiceNow Bell"
      VALUE "FileVersion", "{3}"
      VALUE "InternalName", "snow-bell"
      VALUE "LegalCopyright", "(c) StofflHD and Claude"
      VALUE "OriginalFilename", "snow-bell.exe"
      VALUE "ProductName", "ServiceNow Bell"
      VALUE "ProductVersion", "{3}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        nums[0], nums[1], nums[2], version
    )
    .unwrap();
    drop(f);
    embed_resource::compile(&rc, embed_resource::NONE).manifest_optional().unwrap();
}
