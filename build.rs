use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icons/glassview.ico");
    println!("cargo:rerun-if-changed=ui/index.html");
    println!("cargo:rerun-if-changed=CHANGELOG.md");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-env-changed=GLASSVIEW_UPDATE_PUBLIC_KEY");

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let (major, minor, patch) = parse_version(&version);

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());

        // 1. Embed Per-Monitor V2 DPI manifest via MSVC linker, with the version synced
        // from Cargo.toml so assets/app.manifest never needs a manual bump.
        let manifest_template =
            std::fs::read_to_string(manifest_dir.join("assets").join("app.manifest"))
                .expect("read assets/app.manifest");
        let manifest_path = out_dir.join("app.manifest");
        std::fs::write(
            &manifest_path,
            manifest_template.replace("__APP_VERSION_4__", &format!("{major}.{minor}.{patch}.0")),
        )
        .expect("write generated app.manifest");
        println!("cargo:rustc-link-arg-bin=glassview=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=glassview=/MANIFESTINPUT:{}",
            manifest_path.display()
        );

        // 2. Compile the generated RC (App Icon ID=1 + Win32 VERSIONINFO "琉璃看图").
        // The template keeps relative icon paths, so generate the RC next to the original
        // icon directory and clean it up after rc.exe finishes.
        let rc_template = std::fs::read_to_string(manifest_dir.join("assets").join("app.rc"))
            .expect("read assets/app.rc");
        let rc_path = out_dir.join("glassview_version.rc");
        let icon_path = manifest_dir
            .join("assets")
            .join("icons")
            .join("glassview.ico")
            .display()
            .to_string()
            .replace('\\', "\\\\");
        let generated_rc = rc_template
            .replace("__APP_VERSION__", &version)
            .replace(
                "__APP_VERSION_COMMA__",
                &format!("{major},{minor},{patch},0"),
            )
            .replace(
                "1 ICON \"icons/glassview.ico\"",
                &format!("1 ICON \"{icon_path}\""),
            );
        std::fs::write(&rc_path, generated_rc).expect("write generated app.rc");
        let res_path = out_dir.join("glassview.res");
        if let Some(rc_exe) = find_rc_exe() {
            let status = Command::new(rc_exe)
                .args([
                    "/nologo",
                    "/c65001",
                    "/fo",
                    &res_path.to_string_lossy(),
                    &rc_path.to_string_lossy(),
                ])
                .status();
            if matches!(status, Ok(s) if s.success()) && res_path.exists() {
                println!("cargo:rustc-link-arg-bin=glassview={}", res_path.display());
            } else {
                println!("cargo:warning=rc.exe failed to compile assets/app.rc");
            }
        } else {
            println!("cargo:warning=Windows SDK rc.exe not found; skipping icon/version resource");
        }
    }
}

fn parse_version(version: &str) -> (u32, u32, u32) {
    let main = version.split('-').next().unwrap_or(version);
    let mut parts = main.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path) = Command::new("where").arg("rc.exe").output() {
        if path.status.success() {
            let s = String::from_utf8_lossy(&path.stdout);
            if let Some(first) = s.lines().next() {
                let p = PathBuf::from(first.trim());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(&kits) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for v in versions.into_iter().rev() {
            let candidate = v.join("x64").join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
