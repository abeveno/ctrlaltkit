//! Ứng dụng cài từ Microsoft Store của người dùng này.

use anyhow::{Result, bail};
use fc_model::lang::tr;
use windows::ApplicationModel::{Package, PackageSignatureKind};
use windows::Management::Deployment::{PackageManager, PackageTypes};
use windows::core::HSTRING;

use crate::list::{Kind, Program};

fn program(package: &Package) -> Option<Program> {
    if package.IsFramework().ok()? || package.IsResourcePackage().ok()? || package.SignatureKind().ok()? == PackageSignatureKind::System {
        return None;
    }
    let id = package.Id().ok()?;
    let name = package.DisplayName().ok()?.to_string();
    // Gói đi kèm một ứng dụng thường không có tên để hiện.
    if name.trim().is_empty() || name.starts_with("ms-resource:") {
        return None;
    }
    let version = id.Version().ok()?;
    let installed = package.InstalledDate().ok().and_then(|d| u64::try_from(d.UniversalTime / 10_000_000 - 11_644_473_600).ok());
    Some(Program {
        kind: Kind::Store { package: id.FullName().ok()?.to_string() },
        name,
        version: format!("{}.{}.{}.{}", version.Major, version.Minor, version.Build, version.Revision),
        publisher: package.PublisherDisplayName().unwrap_or_default().to_string(),
        size: None,
        installed,
        folder: package.InstalledPath().ok().map(|p| p.to_string().into()),
        icon: logo(package).map(|path| (path, 0)),
        uninstall: String::new(),
        quiet: None,
        product: None,
        page: None,
    })
}

/// File logo; tên trong gói không có phần cỡ ảnh, nên phải tìm bản thật nằm cạnh.
fn logo(package: &Package) -> Option<std::path::PathBuf> {
    let uri = package.Logo().ok()?.RawUri().ok()?.to_string();
    let path = std::path::PathBuf::from(uri.strip_prefix("file:///").unwrap_or(&uri).replace("%20", " ").replace('/', "\\"));
    if path.is_file() {
        return Some(path);
    }
    let stem = path.file_stem()?.to_string_lossy().to_lowercase();
    let mut found: Vec<_> = std::fs::read_dir(path.parent()?).ok()?.flatten().map(|e| e.path()).filter(|p| {
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        name.starts_with(&format!("{stem}.")) && name.ends_with(".png") && !name.contains("contrast")
    }).collect();
    found.sort_by_key(|p| p.metadata().map_or(0, |m| m.len()));
    found.pop()
}

pub fn list() -> Vec<Program> {
    let packages = PackageManager::new().and_then(|m| m.FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main));
    packages.map(|list| list.into_iter().filter_map(|p| program(&p)).collect()).unwrap_or_default()
}

pub fn is_installed(package: &str) -> bool {
    PackageManager::new().and_then(|m| m.FindPackageByUserSecurityIdPackageFullName(&HSTRING::new(), &HSTRING::from(package))).is_ok()
}

/// Gỡ cho người dùng này; không cần quyền quản trị. Chờ tới khi xong.
pub fn remove(program: &Program) -> Result<()> {
    let Kind::Store { package } = &program.kind else { bail!("not a Store app") };
    let result = PackageManager::new()?.RemovePackageAsync(&HSTRING::from(package))?.get()?;
    if is_installed(package) {
        let reason = result.ErrorText().unwrap_or_default().to_string();
        bail!("{} {reason}", tr("Windows could not remove this app.", "Windows không gỡ được ứng dụng này."));
    }
    Ok(())
}
