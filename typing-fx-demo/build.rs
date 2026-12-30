fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-changed=icon.rc");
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
        // Comctl32 v6 清单：启用 Win10/11 原生视觉样式（圆角、Fluent 主题、深色控件）
        let manifest_src = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
      <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}"/>
      <supportedOS Id="{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}"/>
    </application>
  </compatibility>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;
        let manifest_path = out.join("app.manifest");
        let _ = std::fs::write(&manifest_path, manifest_src);
        let rc_src = std::fs::read_to_string("icon.rc").unwrap_or_default()
            .replace("__ICON__", &ico)
            .replace("__MANIFEST__", &manifest_path.to_string_lossy().replace('\\', "\\\\"))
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
