//! Embeds `assets/icon.ico` (`RT_ICON` + `RT_GROUP_ICON`) and the Windows 10/11
//! Application Manifest (`RT_MANIFEST`, ID 1) into `lovelyshell.exe` on Windows MSVC
//! without relying on external `rc.exe` on `PATH`.

use std::env;
use std::fs;
use std::path::PathBuf;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;
const RES_FLAG_ICON: u16 = 0x1010; // MOVEABLE | DISCARDABLE
const RES_FLAG_GROUP_ICON: u16 = 0x1030; // MOVEABLE | PURE | DISCARDABLE
const RES_FLAG_MANIFEST: u16 = 0x0030; // MOVEABLE | PURE

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("icon.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    let ico_bytes = fs::read(&ico_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", ico_path.display()));
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());
    let manifest_xml = build_app_manifest_xml(&pkg_version);
    let res_bytes = build_win32_res(&ico_bytes, manifest_xml.as_bytes())
        .unwrap_or_else(|e| panic!("invalid {}: {e}", ico_path.display()));

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("lovelyshell_resources.res");
    fs::write(&res_path, &res_bytes)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", res_path.display()));

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        // MSVC link.exe invokes cvtres.exe automatically when passed a .res file.
        println!("cargo:rustc-link-arg-bin=lovelyshell={}", res_path.display());
    }
}

fn format_manifest_version_quad(semver: &str) -> String {
    let clean = semver
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("0.1.0");
    let mut parts: Vec<u16> = clean
        .split('.')
        .filter_map(|p| p.parse::<u16>().ok())
        .take(4)
        .collect();
    while parts.len() < 4 {
        parts.push(0);
    }
    if parts.iter().all(|&n| n == 0) {
        return "0.1.0.0".into();
    }
    format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3])
}

fn build_app_manifest_xml(pkg_version: &str) -> String {
    let version_quad = format_manifest_version_quad(pkg_version);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity
    version="{version_quad}"
    processorArchitecture="*"
    name="LovelyShell"
    type="win32"
  />
  <description>LovelyShell</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <!-- Windows 10 and Windows 11 -->
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
      <!-- Windows 8.1 -->
      <supportedOS Id="{{1f676c76-80e1-4239-95bb-83d0f6d0da78}}"/>
      <!-- Windows 8 -->
      <supportedOS Id="{{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="*"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
</assembly>
"#
    )
}

fn build_win32_res(ico: &[u8], manifest_xml: &[u8]) -> Result<Vec<u8>, String> {
    if ico.len() < 6 {
        return Err("ICO header truncated".into());
    }
    let reserved = read_u16_le(ico, 0);
    let ico_type = read_u16_le(ico, 2);
    let count = read_u16_le(ico, 4) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 {
        return Err(format!(
            "unexpected ICO header (reserved={reserved}, type={ico_type}, count={count})"
        ));
    }

    let dir_end = 6usize
        .checked_add(count.checked_mul(16).ok_or("ICO count overflow")?)
        .ok_or("ICO directory overflow")?;
    if ico.len() < dir_end {
        return Err("ICO directory truncated".into());
    }

    let mut out = Vec::with_capacity(ico.len() + manifest_xml.len() + 512);

    // 1. Mandatory 32-byte empty 32-bit .RES signature record.
    write_res_record(&mut out, 0, 0, 0, 0, &[]);

    // 2. Emit each icon frame as RT_ICON (1..=count) and collect GRPICONDIRENTRY table.
    let mut group_dir = Vec::with_capacity(6 + count * 14);
    group_dir.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    group_dir.extend_from_slice(&1u16.to_le_bytes()); // idType = ICON
    group_dir.extend_from_slice(&(count as u16).to_le_bytes()); // idCount

    for i in 0..count {
        let entry_off = 6 + i * 16;
        let bytes_in_res = read_u32_le(ico, entry_off + 8) as usize;
        let image_offset = read_u32_le(ico, entry_off + 12) as usize;
        let image_end = image_offset
            .checked_add(bytes_in_res)
            .ok_or("ICO image offset overflow")?;
        if image_end > ico.len() {
            return Err(format!("ICO entry {i} out of bounds"));
        }

        let res_id = u16::try_from(i + 1).map_err(|_| "too many icon frames")?;
        write_res_record(
            &mut out,
            RT_ICON,
            res_id,
            RES_FLAG_ICON,
            LANG_EN_US,
            &ico[image_offset..image_end],
        );

        // GRPICONDIRENTRY: first 12 bytes match ICONDIRENTRY, followed by u16 resource ID.
        group_dir.extend_from_slice(&ico[entry_off..entry_off + 12]);
        group_dir.extend_from_slice(&res_id.to_le_bytes());
    }

    // 3. Emit RT_GROUP_ICON with ID 1 (default primary Windows executable icon).
    write_res_record(
        &mut out,
        RT_GROUP_ICON,
        1,
        RES_FLAG_GROUP_ICON,
        LANG_EN_US,
        &group_dir,
    );

    // 4. Emit RT_MANIFEST with ID 1 (CREATEPROCESS_MANIFEST_RESOURCE_ID).
    write_res_record(
        &mut out,
        RT_MANIFEST,
        1,
        RES_FLAG_MANIFEST,
        LANG_EN_US,
        manifest_xml,
    );

    Ok(out)
}

fn write_res_record(
    out: &mut Vec<u8>,
    type_id: u16,
    name_id: u16,
    memory_flags: u16,
    language_id: u16,
    data: &[u8],
) {
    let data_size = u32::try_from(data.len()).expect("resource payload exceeds u32");
    let header_size: u32 = 32;

    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&header_size.to_le_bytes());
    // Integer TYPE ordinal: 0xFFFF followed by type_id (u16 LE)
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    // Integer NAME ordinal: 0xFFFF followed by name_id (u16 LE)
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&memory_flags.to_le_bytes());
    out.extend_from_slice(&language_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics

    out.extend_from_slice(data);

    // Pad record to 4-byte alignment.
    let pad = (4 - (data.len() % 4)) % 4;
    out.resize(out.len() + pad, 0);
}

fn read_u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}

fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}
