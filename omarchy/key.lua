local binary = os.getenv("HOME") .. "/.local/bin/tasto"
local file = io.open(binary, "r")
if file then
  file:close()
  o.rebind("SUPER + SHIFT + CTRL + A", "CozyCode", "tasto open")
end
