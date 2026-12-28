//! Offer installed editors only. Discovery is part of the checkout worker.
use rune::{Color, El, icon};
use std::{os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Editor {
    Code,
    Zed,
}

impl Editor {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Code => "Open in VS Code",
            Self::Zed => "Open in Zed",
        }
    }

    fn bundle(self) -> &'static str {
        match self {
            Self::Code => "/Applications/Visual Studio Code.app",
            Self::Zed => "/Applications/Zed.app",
        }
    }

    fn executable(self) -> Option<PathBuf> {
        let names: &[&str] = match self {
            Self::Code => &["code"],
            Self::Zed => &["zeditor", "zed"],
        };
        std::env::split_paths(&std::env::var_os("PATH")?)
            .take(128)
            .filter(|path| path.is_absolute())
            .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
            .find(|path| {
                path.metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })
    }

    fn installed_bundle(self) -> bool {
        cfg!(target_os = "macos") && std::path::Path::new(self.bundle()).is_dir()
    }

    pub(crate) fn command(self, root: &str) -> omarchycode::Result<Command> {
        let mut cmd = if self.installed_bundle() {
            let mut open = Command::new("open");
            open.args(["-a", self.bundle()]);
            open
        } else {
            let path = self
                .executable()
                .ok_or_else(|| omarchycode::Error::Invalid("Editor unavailable".into()))?;
            Command::new(path)
        };
        cmd.arg(root);
        Ok(cmd)
    }

    pub(super) fn mark(self, ink: Color) -> El {
        static CODE: rune::Icon = rune::Icon {
            name: "Visual Studio Code",
            view: 24.,
            body: r#"<path fill="currentColor" fill-rule="evenodd" d="M17 1L23 3.6V20.4L17 23 7.6 14.4 3.2 17.8 1 16.6V7.4L3.2 6.2 7.6 9.6ZM17 6.4L10.1 12 17 17.6ZM3.3 9.3V14.7L6 12Z"/>"#,
        };
        static ZED: rune::Icon = rune::Icon {
            name: "Zed",
            view: 24.,
            body: r#"<path fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" d="M3 10V3H21L3 21H21V14M6.5 10V6.5H17.5M10 10H14M17.5 14V17.5H6.5M14 14H10"/>"#,
        };
        match self {
            Self::Code => icon(&CODE, 16.).color(Color::srgb(0x0000_98e8)),
            Self::Zed => icon(&ZED, 16.).color(ink),
        }
    }
}

pub(super) fn available() -> Vec<Editor> {
    [Editor::Code, Editor::Zed]
        .into_iter()
        .filter(|e| e.installed_bundle() || e.executable().is_some())
        .collect()
}
