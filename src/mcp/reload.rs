use super::Server;
use crate::{
    Result, Store,
    tools::{Kind, Tool},
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, Write},
    path::Path,
    process::{Command, Stdio},
};

impl Store {
    /// Signal a running provider without writing to its configuration.
    /// # Errors
    /// Reports an unavailable thread or scratch folder.
    pub fn request_tool_reload(&self, id: i64) -> Result<()> {
        let _thread = self.thread_by_id(id)?;
        let dir = self.work_folder(id)?;
        tempfile::NamedTempFile::new_in(&dir)?
            .persist(dir.join("reload-tools"))
            .map_err(|e| e.error)?;
        Ok(())
    }
}

impl Server<'_> {
    pub(super) fn reload_tools(&self) -> Result<Value> {
        let id = self.thread(None)?;
        let thread = self.store.thread_by_id(id)?;
        let profile = self.store.profile(&thread.provider)?;
        let roots = Store::context_roots(&self.store.db()?, thread.project, id)?;
        let folder = roots
            .first()
            .ok_or_else(|| crate::rpc::invalid("Missing project folder"))?;
        self.store.request_tool_reload(id)?;
        let off = self.store.tools_off()?;
        let enabled = |kind, name: &str| {
            !off.contains(&Tool {
                agent: profile.command.clone(),
                kind,
                name: name.to_owned(),
            })
        };
        let found = profile.abilities(Path::new(folder));
        let skills: Vec<_> = found
            .skills
            .iter()
            .filter(|s| enabled(Kind::Skill, &s.name))
            .map(|s| json!({"name":s.name,"path":s.path}))
            .collect();
        let servers: Vec<_> = found
            .servers
            .iter()
            .filter(|s| s.on && enabled(Kind::Server, &s.name))
            .map(|s| &s.name)
            .collect();
        Ok(json!({"skills":skills,"servers":servers,"note":found.note,
            "refresh":if profile.command=="codex" {"Requested a live refresh. Search again and read updated skill files."}
            else {"Catalog rescanned. The provider controls live tool availability."}}))
    }

    /// An installed server can be replaced while a model is using it.
    /// Finish the current request first. Forward the next line and buffered
    /// input to the new executable, keeping this exact thread and stdio.
    /// # Errors
    /// Reports an unavailable executable or broken pipe.
    pub fn serve_installed(&self, mut input: impl BufRead, mut output: impl Write) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let path = std::env::current_exe()?;
        let identity = || path.metadata().ok().map(|m| (m.dev(), m.ino()));
        let initial = identity();
        let mut line = String::new();
        for _ in 0..1_000_000 {
            use std::io::Read;
            line.clear();
            if input.by_ref().take(super::MAX_LINE).read_line(&mut line)? == 0 {
                return Ok(());
            }
            crate::check(line.ends_with('\n') || line.len() < 4_194_304, "Too long")?;
            if identity().is_some_and(|new| Some(new) != initial) {
                let mut child = Command::new(&path)
                    .arg("mcp")
                    .stdin(Stdio::piped())
                    .spawn()?;
                let result = (|| -> Result<()> {
                    let mut pipe = child
                        .stdin
                        .take()
                        .ok_or_else(|| crate::rpc::invalid("Missing MCP input"))?;
                    writeln!(
                        output,
                        "{}",
                        json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})
                    )?;
                    output.flush()?;
                    pipe.write_all(line.as_bytes())?;
                    std::io::copy(&mut input, &mut pipe)?;
                    Ok(())
                })();
                let status = child.wait()?;
                result?;
                return crate::check(status.success(), "Replacement MCP server exited");
            }
            self.serve(line.as_bytes(), &mut output)?;
        }
        Err(crate::rpc::invalid("MCP request limit reached"))
    }
}
