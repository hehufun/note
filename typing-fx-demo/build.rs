fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-changed=icon.rc");
    println!("cargo:rerun-if-changed=src/composition.cpp");
    println!("cargo:rerun-if-changed=src/composition.h");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());

    let rc = std::env::var_os("RC")
        .map(std::path::PathBuf::from)
        .or_else(find_rc);
    if let Some(rc) = rc {
        // 版本号唯一来源 Cargo.toml：同时注入资源表与 Rust 的 env!("CARGO_PKG_VERSION")
        let ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
        let short = format!("{}.{}",
            std::env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_default(),
            std::env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_default());
        let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        let ico = std::path::Path::new(&manifest).join("icon.ico")
            .to_string_lossy().replace('\\', "\\\\");
        let rc_src = std::fs::read_to_string("icon.rc").unwrap_or_default()
            .replace("__ICON__", &ico)
            .replace("__COMMAVER__", &ver.replace('.', ","))
            .replace("__FULLVER__", &format!("{}.0", ver))
            .replace("__VER__", &short);
        let rc_file = out.join("icon.rc");
        let _ = std::fs::write(&rc_file, rc_src);
        let res = out.join("icon.res");
        let status = std::process::Command::new(&rc)
            .arg("/nologo")
            .arg(format!("/fo{}", res.display()))
            .arg(&rc_file)
            .status();
        match status {
            Ok(s) if s.success() => println!("cargo:rustc-link-arg={}", res.display()),
            _ => println!("cargo:warning=icon resource compile failed, exe will use default icon"),
        }
    }

    let Some(cl) = find_cl() else {
        println!("cargo:warning=MSVC cl.exe not found, composition backend unavailable");
        return;
    };
    let Some(sdk) = find_sdk() else {
        println!("cargo:warning=Windows SDK not found, composition backend unavailable");
        return;
    };
    let inc = sdk.join("Include");
    let Some(ver) = newest_dir(&inc) else { return };
    let inc = inc.join(&ver);
    let msvc_inc = cl.ancestors().nth(4).unwrap().join("include");
    let obj = out.join("composition.obj");
    let output = std::process::Command::new(&cl)
        .arg("/nologo")
        .args(["/std:c++20", "/EHsc", "/O2", "/MD", "/c"])
        .arg(format!("/I{}", msvc_inc.display()))
        .arg(format!("/I{}", inc.join("um").display()))
        .arg(format!("/I{}", inc.join("ucrt").display()))
        .arg(format!("/I{}", inc.join("shared").display()))
        .arg(format!("/I{}", inc.join("cppwinrt").display()))
        .arg(format!("/I{}", inc.join("winrt").display()))
        .arg(format!("/Fo{}", obj.display()))
        .arg("src/composition.cpp")
        .output();
    match output {
        Ok(o) if o.status.success() => {
            println!("cargo:rustc-link-arg={}", obj.display());
            for lib in ["WindowsApp", "d3d11", "dxgi", "d2d1", "ole32", "oleaut32"] {
                println!("cargo:rustc-link-lib={}", lib);
            }
        }
        Ok(o) => panic!("composition.cpp compile failed:\n{}",
            format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))),
        Err(e) => panic!("cl.exe spawn failed: {}", e),
    }
}

fn newest_dir(path: &std::path::Path) -> Option<String> {
    let mut dirs: Vec<String> = std::fs::read_dir(path).ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    dirs.sort();
    dirs.pop()
}

fn find_sdk() -> Option<std::path::PathBuf> {
    for root in ["C:/Program Files (x86)/Windows Kits/10", "C:/Program Files/Windows Kits/10"] {
        if std::path::Path::new(root).is_dir() {
            return Some(std::path::PathBuf::from(root));
        }
    }
    None
}

fn find_cl() -> Option<std::path::PathBuf> {
    let mut cands: Vec<std::path::PathBuf> = Vec::new();
    for root in ["C:/Program Files/Microsoft Visual Studio",
                 "C:/Program Files (x86)/Microsoft Visual Studio"] {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        for e in entries.flatten() {
            let Ok(editions) = std::fs::read_dir(e.path()) else { continue };
            for ed in editions.flatten() {
                let p = ed.path().join("VC/Tools/MSVC");
                let Ok(vers) = std::fs::read_dir(&p) else { continue };
                for v in vers.flatten() {
                    let cl = v.path().join("bin/Hostx64/x64/cl.exe");
                    if cl.is_file() { cands.push(cl); }
                }
            }
        }
    }
    cands.sort();
    cands.pop()
}

fn find_rc() -> Option<std::path::PathBuf> {
    let mut cands: Vec<std::path::PathBuf> = Vec::new();
    for root in ["C:/Program Files (x86)/Windows Kits/10/bin",
                 "C:/Program Files/Windows Kits/10/bin"] {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        for e in entries.flatten() {
            let p = e.path().join("x64/rc.exe");
            if p.is_file() { cands.push(p); }
        }
    }
    cands.sort();
    cands.pop()
}
