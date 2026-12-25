use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/icons/camera-studio.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_path = manifest_dir
        .join("../../assets/icons/camera-studio.ico")
        .canonicalize()
        .unwrap_or_else(|_| manifest_dir.join("../../assets/icons/camera-studio.ico"));
    if !ico_path.is_file() {
        println!(
            "cargo:warning=未找到 Windows 图标文件 {}，跳过 .exe 图标嵌入",
            ico_path.display()
        );
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("camera-studio.rc");
    // Use forward slashes and escape quotes for .rc syntax compatibility.
    let rc_ico = ico_path
        .to_string_lossy()
        .replace('\\', "/")
        .replace('"', "\"\"");
    let rc_content = format!("1 ICON \"{rc_ico}\"\n");
    if let Err(err) = fs::write(&rc_path, rc_content) {
        println!(
            "cargo:warning=无法写入资源脚本 {}: {err}",
            rc_path.display()
        );
        return;
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        embed_msvc(&rc_path, &out_dir);
    } else if target_env == "gnu" {
        embed_gnu(&rc_path, &out_dir);
    } else {
        println!("cargo:warning=未知的 Windows 目标 ABI ({target_env})，跳过 .exe 图标嵌入");
    }
}

fn embed_msvc(rc_path: &Path, out_dir: &Path) {
    let res_path = out_dir.join("camera-studio.res");
    let mut candidates: Vec<PathBuf> = vec![PathBuf::from("rc.exe"), PathBuf::from("llvm-rc")];
    candidates.extend(find_windows_kit_rc());

    for rc in candidates {
        let ok = if rc.file_name().and_then(|n| n.to_str()) == Some("llvm-rc") {
            Command::new(&rc)
                .arg("/FO")
                .arg(&res_path)
                .arg(rc_path)
                .status()
        } else {
            Command::new(&rc)
                .arg("/nologo")
                .arg(format!("/fo{}", res_path.display()))
                .arg(rc_path)
                .status()
        };
        if let Ok(status) = ok {
            if status.success() && res_path.is_file() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
                return;
            }
        }
    }
    println!("cargo:warning=未找到 rc.exe 或 llvm-rc，跳过 Windows .exe 图标嵌入");
}

fn embed_gnu(rc_path: &Path, out_dir: &Path) {
    let obj_path = out_dir.join("camera-studio-res.o");
    let candidates = [
        "windres",
        "x86_64-w64-mingw32-windres",
        "aarch64-w64-mingw32-windres",
        "llvm-windres",
    ];
    for windres in candidates {
        let status = Command::new(windres)
            .arg("-O")
            .arg("coff")
            .arg("-i")
            .arg(rc_path)
            .arg("-o")
            .arg(&obj_path)
            .status();
        if let Ok(status) = status {
            if status.success() && obj_path.is_file() {
                println!("cargo:rustc-link-arg-bins={}", obj_path.display());
                return;
            }
        }
    }
    println!("cargo:warning=未找到 windres，跳过 Windows .exe 图标嵌入");
}

fn find_windows_kit_rc() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let bases = [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
    ];
    let arch_order = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => ["arm64", "x64", "x86"],
        Ok("x86") => ["x86", "x64", "arm64"],
        _ => ["x64", "arm64", "x86"],
    };
    for base in bases {
        let Ok(entries) = fs::read_dir(base) else {
            continue;
        };
        let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        versions.sort();
        versions.reverse();
        for ver in versions {
            for arch in arch_order {
                let candidate = ver.join(arch).join("rc.exe");
                if candidate.is_file() {
                    found.push(candidate);
                }
            }
        }
    }
    found
}
