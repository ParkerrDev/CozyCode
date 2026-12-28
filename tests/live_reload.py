"""Exercise a live provider, isolated project and in-place MCP binary update."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

PROVIDER = '''
import json,os,sys
from pathlib import Path

def send(**fields):
    print(json.dumps(fields),flush=True)

started=False
manual=False
refreshed=set()
for line in sys.stdin:
    request=json.loads(line)
    method=request["method"]
    i=request.get("id")
    params=request.get("params",{})
    if method=="thread/start":
        assert not started
        send(id=i,result={"thread":{"id":"same"}})
    elif method=="turn/start":
        assert not started
        started=True
        send(id=i,result={"turn":{"id":"active"}})
        root=Path(os.environ["HOME"])/".codex"
        root.mkdir(exist_ok=True)
        (root/"config.toml").write_text('[mcp_servers.test]\\ncommand="example"\\n')
        skill=root/"skills"/"sample"
        skill.mkdir(parents=True)
        (skill/"SKILL.md").write_text("---\\nname: sample\\ndescription: Example\\n---\\nHello")
    elif method=="skills/list":
        assert params["forceReload"]
        refreshed.add(method)
        send(id=i,result={"data":[]})
    elif method=="config/mcpServer/reload":
        assert started
        refreshed.add(method)
        send(id=i,result={})
    elif method=="turn/steer":
        assert params["threadId"]=="same" and params["expectedTurnId"]=="active"
        assert manual and len(refreshed)==2
        send(id=i,result={"turnId":"active"})
        send(method="item/completed",params=dict(threadId="same",turnId="active",
             item=dict(type="agentMessage",id="done",text="refreshed")))
        send(method="turn/completed",params=dict(threadId="same",turn=dict(id="active",status="completed")))
        break
    elif i is not None:
        send(id=i,result={})
    if not manual and len(refreshed)==2:
        # File discovery worked. Request another reload without editing any config.
        refreshed.clear()
        manual=True
        (Path(os.environ["COZYCODE_SCRATCH"])/"reload-tools").touch()
'''


def exercise(app, root):
    project = root / "project"
    project.mkdir()
    data = str(root / "data")
    env = dict(os.environ, HOME=str(root), CODEX_HOME=str(root / ".codex"),
               TASTO_HOME=data, PBRAINCODE_HOME=data,
               OMARCHYCODE_HOME=data, PATH=f"{root}:/usr/bin:/bin", OMARCHYCODE_KEEP="off")
    script = root / "codex"
    script.write_text(f"#!{sys.executable}\n" + PROVIDER)
    script.chmod(0o700)

    def run(*args):
        proc = subprocess.run([app, *map(str, args)], cwd=project, env=env,
                              capture_output=True, text=True, timeout=20)
        assert proc.returncode == 0, (args, proc.stderr)
        return proc.stdout

    run("project", "Demo", project)
    thread = json.loads(run("new", 1, "Codex"))
    run("send", thread, "Install a tool")
    rows = json.loads(run("messages", thread))
    assert len(rows) == 2 and rows[-1]["body"] == "refreshed", rows

    server = root / "omarchycode"
    shutil.copy2(app, server)
    env["OMARCHYCODE_THREAD"] = str(thread)
    with subprocess.Popen([server, "mcp"], cwd=project, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True) as process:
        def ask(i, method, **params):
            print(json.dumps(dict(jsonrpc="2.0", id=i, method=method, params=params)),
                  file=process.stdin, flush=True)
            return json.loads(process.stdout.readline())

        first = ask(1, "initialize")
        assert first["result"]["capabilities"]["tools"]["listChanged"]
        shutil.copy2(app, root / "updated")
        (root / "updated").replace(server)
        assert ask(2, "tools/list")["method"] == "notifications/tools/list_changed"
        tools = json.loads(process.stdout.readline())["result"]["tools"]
        assert any(tool["name"] == "reload_tools" for tool in tools)
        answer = ask(3, "tools/call", name="reload_tools", arguments={})
        assert not answer["result"]["isError"], answer
        catalog = json.loads(answer["result"]["content"][0]["text"])
        assert "test" in catalog["servers"], catalog["servers"]
        assert any(skill["name"] == "sample" for skill in catalog["skills"]), catalog["skills"]

        def call(i, tool, **arguments):
            response = ask(i, "tools/call", name=tool, arguments=arguments)["result"]
            assert not response["isError"], response
            return json.loads(response["content"][0]["text"])

        # The same connection can use the installed layout API right away.
        initial, = call(4, "get_settings", query="live_ui")
        assert "details" in initial["areas"]["toolbar"]["default"]
        saved = call(5, "change_setting", name="live_ui",
                     value={"if_revision": initial["revision"], "toolbar": ["side"]})
        assert saved["now"]["toolbar"] == ["side"]
        current, = call(6, "get_settings", query="live_ui")
        assert current["revision"] == saved["revision"] != initial["revision"]
        restored = call(7, "change_setting", name="live_ui", value="undo")
        assert restored["revision"] == initial["revision"]
        assert len(json.loads(run("messages", thread))) == 2
        process.stdin.close()
        assert process.wait(timeout=10) == 0


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        exercise(Path(sys.argv[1]).resolve(), Path(folder).resolve())
    print("Live tool refresh kept the same turn, thread and MCP connection.")
