#!/usr/bin/env python3
"""Omarchy default audit: what Omarchy installed, and the evidence of use.

Read-only. Prints JSON: webapps, tuis, packages, mise_tools, services.
Evidence: steward's screen time record, atuin's shell history, and atime
on each package's programs (relatime, so only a read after the last change
counts; mass reads such as a backup or an index make it unreliable).
"""
import glob
import json
import os
import re
import sqlite3
import subprocess
import time

HOME = os.path.expanduser("~")
NOW = time.time()
OMARCHY = "/usr/share/omarchy/install"
APPS = os.path.join(HOME, ".local/share/applications")


def run(*argv):
    out = subprocess.run(argv, capture_output=True, text=True, check=False)
    return out.stdout


def screen():
    data = json.loads(run("steward", "apps", "--days", "3650", "--json"))
    return {a["app"].lower(): a["seconds"] for a in data["apps"]}


SCREEN = screen()


def shell_counts():
    db = os.path.join(HOME, ".local/share/atuin/history.db")
    con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    counts, last = {}, {}
    for cmd, ts in con.execute("select command, timestamp from history"):
        words = re.split(r"[|;&]+", cmd)
        for part in words:
            toks = part.strip().split()
            while toks and (toks[0] in ("sudo", "env", "time", "exec", "uwsm-app", "--") or "=" in toks[0]):
                toks = toks[1:]
            if not toks:
                continue
            name = os.path.basename(toks[0])
            counts[name] = counts.get(name, 0) + 1
            last[name] = max(last.get(name, 0), ts / 1e9)
    return counts, last


SHELL, SHELL_LAST = shell_counts()


def desktop(path):
    fields = {}
    for line in open(path, errors="replace"):
        if line.startswith("[") and fields:
            break
        if "=" in line:
            k, v = line.rstrip("\n").split("=", 1)
            fields.setdefault(k, v)
    return fields


def webapps_and_tuis():
    webapps, tuis = [], []
    for path in sorted(glob.glob(os.path.join(APPS, "*.desktop"))):
        f = desktop(path)
        exe = f.get("Exec", "")
        if "omarchy-launch-webapp" in exe or "omarchy-webapp-handler" in exe:
            url = exe.split()[-1].strip("\"'") if exe.split() else ""
            cls = run("omarchy-webapp-window-class", url).strip() if url.startswith("http") else ""
            # Chromium names an app window chrome-SITE, Brave brave-SITE.
            secs = SCREEN.get(cls.lower(), 0) + SCREEN.get(re.sub(r"^chrome-", "brave-", cls.lower()), 0)
            webapps.append({"name": f.get("Name", ""), "file": path, "url": url,
                            "class": cls, "seconds": secs})
        m = re.search(r"--app-id=(TUI\.\S+)", exe)
        if m:
            cls = m.group(1)
            tuis.append({"name": f.get("Name", ""), "file": path, "class": cls,
                         "seconds": SCREEN.get(cls.lower(), 0)})
    return webapps, tuis


def package_lists():
    names = []
    for path in sorted(glob.glob(os.path.join(OMARCHY, "omarchy-*.packages"))):
        lst = os.path.basename(path)
        for line in open(path):
            line = line.split("#")[0].strip()
            if line:
                names.append((line, lst))
    return names


def installed():
    return set(run("pacman", "-Qq").split())


def info(pkg):
    out = run("pacman", "-Qi", pkg)
    def field(name):
        m = re.search(rf"^{name}\s*:\s*(.*)$", out, re.M)
        return m.group(1).strip() if m else ""
    return field("Description"), field("Required By"), field("Install Date"), field("Installed Size")


def files(pkg):
    return [l.split(" ", 1)[1] for l in run("pacman", "-Ql", pkg).splitlines() if " " in l]


def used_after_update(path):
    try:
        st = os.stat(path)
    except OSError:
        return None
    # relatime: an atime past the file's last change means it was read since.
    return st.st_atime if st.st_atime > st.st_ctime + 60 else 0


def packages():
    have = installed()
    rows = []
    for pkg, lst in package_lists():
        if pkg not in have:
            continue
        desc, req, date, size = info(pkg)
        fl = files(pkg)
        bins = [p for p in fl if p.startswith("/usr/bin/") and not p.endswith("/")]
        launchers = [p for p in fl if p.startswith("/usr/share/applications/") and p.endswith(".desktop")]
        units = [p for p in fl if re.search(r"/systemd/(system|user)/[^/]+\.(service|timer|socket)$", p)]
        bin_use = {}
        for b in bins[:40]:
            bin_use[os.path.basename(b)] = used_after_update(b)
        classes = []
        for d in launchers:
            f = desktop(d)
            for key in (f.get("StartupWMClass", ""), os.path.basename(d)[:-8]):
                if key:
                    classes.append(key.lower())
        secs = sum(SCREEN.get(c, 0) for c in set(classes))
        shell = sum(SHELL.get(os.path.basename(b), 0) for b in bins)
        last_shell = max([SHELL_LAST.get(os.path.basename(b), 0) for b in bins] or [0])
        last_exec = max([v for v in bin_use.values() if v] or [0])
        rows.append({
            "pkg": pkg, "list": lst, "desc": desc,
            "required_by": "" if req == "None" else req,
            "installed": date, "size": size,
            "bins": len(bins), "launchers": len(launchers), "units": [os.path.basename(u) for u in units],
            "screen_seconds": secs, "shell_uses": shell,
            "last_shell": time.strftime("%Y-%m-%d", time.localtime(last_shell)) if last_shell else "",
            "last_exec": time.strftime("%Y-%m-%d", time.localtime(last_exec)) if last_exec else "",
        })
    return rows


MISE_TOOLS = "/etc/mise/conf.d/omarchy-tools.toml"
MISE_INSTALLS = os.path.join(HOME, ".local/share/mise/installs")


def du(path):
    total = 0
    for root, _dirs, names in os.walk(path):
        for n in names:
            try:
                total += os.lstat(os.path.join(root, n)).st_size
            except OSError:
                pass
    return total


def mise_tools():
    """Omarchy's default mise tools: lazy, so each installs when first run."""
    import tomllib
    try:
        tools = tomllib.load(open(MISE_TOOLS, "rb")).get("tools", {})
    except OSError:
        return []
    rows = []
    for name, spec in tools.items():
        spec = spec if isinstance(spec, dict) else {}
        folder = os.path.join(MISE_INSTALLS, re.sub(r"[:/@]+", "-", name).strip("-"))
        bins = spec.get("lazy_bins") or [name.split("/")[-1].split(":")[-1]]
        rows.append({
            "tool": name, "installed": os.path.isdir(folder),
            "bytes": du(folder) if os.path.isdir(folder) else 0,
            "auto_update": spec.get("auto_update", ""),
            "shell_uses": sum(SHELL.get(b, 0) for b in bins),
            "last_shell": max([SHELL_LAST.get(b, 0) for b in bins] or [0]),
        })
    for r in rows:
        r["last_shell"] = time.strftime("%Y-%m-%d", time.localtime(r["last_shell"])) if r["last_shell"] else ""
    return rows


def services():
    rows = []
    for scope, argv in (("system", ["systemctl"]), ("user", ["systemctl", "--user"])):
        out = run(*argv, "list-unit-files", "--state=enabled", "--no-legend", "--no-pager")
        for line in out.splitlines():
            unit = line.split()[0]
            frag = run(*argv, "show", "-p", "FragmentPath", "--value", unit).strip()
            owner = run("pacman", "-Qoq", frag).strip() if frag.startswith("/usr") else ""
            active = run(*argv, "is-active", unit).strip()
            rows.append({"scope": scope, "unit": unit, "active": active, "owner": owner, "path": frag})
    return rows


if __name__ == "__main__":
    w, t = webapps_and_tuis()
    print(json.dumps({"webapps": w, "tuis": t, "packages": packages(),
                      "mise_tools": mise_tools(), "services": services()}, indent=1))
