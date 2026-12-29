//! Mục "Ctrl-Alt-Kit" trong Quick Actions của Finder: một workflow của Automator trong `~/Library/Services`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

const NAME: &str = "Ctrl-Alt-Kit";

fn place() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not defined")?;
    Ok(Path::new(&home).join("Library/Services").join(format!("{NAME}.workflow")))
}

/// Lệnh mở ứng dụng này với các file đang chọn.
fn command() -> Result<String> {
    let program = std::env::current_exe()?;
    let bundle = program.ancestors().find(|p| p.extension().is_some_and(|e| e == "app"));
    Ok(match bundle {
        Some(bundle) => format!("/usr/bin/open -n -a {} --args --open \"$@\"", quoted(bundle)),
        None => format!("{} --open \"$@\" >/dev/null 2>&1 &", quoted(&program)),
    })
}

fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Ứng dụng đã dời chỗ thì coi như chưa bật.
pub fn is_registered() -> bool {
    let read = || -> Result<bool> { Ok(std::fs::read_to_string(place()?.join("Contents/document.wflow"))?.contains(&escaped(&command()?))) };
    read().unwrap_or(false)
}

pub fn register() -> Result<()> {
    write(&place()?, &command()?)?;
    refresh();
    Ok(())
}

pub fn unregister() -> Result<()> {
    let place = place()?;
    if place.exists() {
        std::fs::remove_dir_all(&place).with_context(|| place.display().to_string())?;
    }
    refresh();
    Ok(())
}

/// Báo cho hệ thống đọc lại danh sách dịch vụ.
fn refresh() {
    let _ = Command::new("/System/Library/CoreServices/pbs").arg("-flush").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

fn write(place: &Path, command: &str) -> Result<()> {
    let contents = place.join("Contents");
    std::fs::create_dir_all(&contents).with_context(|| contents.display().to_string())?;
    std::fs::write(contents.join("Info.plist"), INFORMATION.replace("@NAME@", NAME))?;
    std::fs::write(contents.join("document.wflow"), WORKFLOW.replace("@COMMAND@", &escaped(command)))?;
    Ok(())
}

const INFORMATION: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>NSServices</key>
	<array>
		<dict>
			<key>NSMenuItem</key>
			<dict>
				<key>default</key>
				<string>@NAME@</string>
			</dict>
			<key>NSMessage</key>
			<string>runWorkflowAsService</string>
			<key>NSRequiredContext</key>
			<dict>
				<key>NSApplicationIdentifier</key>
				<string>com.apple.finder</string>
			</dict>
			<key>NSSendFileTypes</key>
			<array>
				<string>public.item</string>
			</array>
		</dict>
	</array>
</dict>
</plist>
"#;

const WORKFLOW: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AMApplicationBuild</key>
	<string>523</string>
	<key>AMApplicationVersion</key>
	<string>2.10</string>
	<key>AMDocumentVersion</key>
	<string>2</string>
	<key>actions</key>
	<array>
		<dict>
			<key>action</key>
			<dict>
				<key>AMAccepts</key>
				<dict>
					<key>Container</key>
					<string>List</string>
					<key>Optional</key>
					<true/>
					<key>Types</key>
					<array>
						<string>com.apple.cocoa.string</string>
					</array>
				</dict>
				<key>AMActionVersion</key>
				<string>2.0.3</string>
				<key>AMApplication</key>
				<array>
					<string>Automator</string>
				</array>
				<key>AMParameterProperties</key>
				<dict>
					<key>COMMAND_STRING</key>
					<dict/>
					<key>CheckedForUserDefaultShell</key>
					<dict/>
					<key>inputMethod</key>
					<dict/>
					<key>shell</key>
					<dict/>
					<key>source</key>
					<dict/>
				</dict>
				<key>AMProvides</key>
				<dict>
					<key>Container</key>
					<string>List</string>
					<key>Types</key>
					<array>
						<string>com.apple.cocoa.string</string>
					</array>
				</dict>
				<key>ActionBundlePath</key>
				<string>/System/Library/Automator/Run Shell Script.action</string>
				<key>ActionName</key>
				<string>Run Shell Script</string>
				<key>ActionParameters</key>
				<dict>
					<key>COMMAND_STRING</key>
					<string>@COMMAND@</string>
					<key>CheckedForUserDefaultShell</key>
					<true/>
					<key>inputMethod</key>
					<integer>1</integer>
					<key>shell</key>
					<string>/bin/sh</string>
					<key>source</key>
					<string></string>
				</dict>
				<key>BundleIdentifier</key>
				<string>com.apple.RunShellScript</string>
				<key>CFBundleVersion</key>
				<string>2.0.3</string>
				<key>CanShowSelectedItemsWhenRun</key>
				<false/>
				<key>CanShowWhenRun</key>
				<true/>
				<key>Category</key>
				<array>
					<string>AMCategoryUtilities</string>
				</array>
				<key>Class Name</key>
				<string>RunShellScriptAction</string>
				<key>InputUUID</key>
				<string>0E9C3A52-3C5B-4B0E-9C0B-5B7E0A6B1D01</string>
				<key>OutputUUID</key>
				<string>0E9C3A52-3C5B-4B0E-9C0B-5B7E0A6B1D02</string>
				<key>UUID</key>
				<string>0E9C3A52-3C5B-4B0E-9C0B-5B7E0A6B1D03</string>
				<key>UnlocalizedApplications</key>
				<array>
					<string>Automator</string>
				</array>
				<key>arguments</key>
				<dict/>
				<key>isViewVisible</key>
				<integer>1</integer>
			</dict>
			<key>isViewVisible</key>
			<integer>1</integer>
		</dict>
	</array>
	<key>connectors</key>
	<dict/>
	<key>workflowMetaData</key>
	<dict>
		<key>serviceApplicationBundleID</key>
		<string>com.apple.finder</string>
		<key>serviceApplicationPath</key>
		<string>/System/Library/CoreServices/Finder.app</string>
		<key>serviceInputTypeIdentifier</key>
		<string>com.apple.Automator.fileSystemObject</string>
		<key>serviceOutputTypeIdentifier</key>
		<string>com.apple.Automator.nothing</string>
		<key>serviceProcessesInput</key>
		<integer>0</integer>
		<key>workflowTypeIdentifier</key>
		<string>com.apple.Automator.servicesMenu</string>
	</dict>
</dict>
</plist>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// Chạy thật bằng Automator với hai file có dấu và khoảng trắng trong tên.
    #[test]
    fn automator_hands_over_the_files() {
        let folder = std::env::temp_dir().join(format!("ctrlaltkit-finder-{}", std::process::id()));
        let place = folder.join("Thử.workflow");
        let output = folder.join("ra & vào.txt");
        write(&place, &format!("printf '%s\\n' \"$@\" > {}", quoted(&output))).unwrap();
        for name in ["Info.plist", "document.wflow"] {
            assert!(Command::new("/usr/bin/plutil").arg("-lint").arg(place.join("Contents").join(name)).status().unwrap().success());
        }
        let files = [folder.join("a b.txt"), folder.join("đọc.txt")];
        files.iter().for_each(|f| std::fs::write(f, "x").unwrap());
        let list = files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\n");
        let mut child = Command::new("/usr/bin/automator").args(["-i", "-"]).arg(&place).stdin(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), list.as_bytes()).unwrap();
        assert!(child.wait().unwrap().success());
        let seen = std::fs::read_to_string(&output);
        std::fs::remove_dir_all(&folder).unwrap();
        // Automator tách dấu khỏi chữ; ứng dụng ghép lại khi nhận.
        use unicode_normalization::UnicodeNormalization;
        assert_eq!(seen.unwrap().trim_end().nfc().collect::<String>(), list);
    }
}
