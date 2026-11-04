# End to end, on a real Windows machine in an Administrator shell (CI): `agent-user install` makes the agents' OS user,
# that user can read none of the owner's secrets, `run` runs a program as it with its own token, and `remove` undoes
# it all. usage: scripts/agent-user-e2e.ps1 <path to unbrowse-node.exe>
$ErrorActionPreference = 'Stop'
$bin = (Resolve-Path $args[0]).Path
$env:UNBROWSE_HOME = Join-Path $env:USERPROFILE '.unbrowse-agent-user-e2e'
Remove-Item -Recurse -Force $env:UNBROWSE_HOME -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $env:UNBROWSE_HOME | Out-Null
Set-Content -NoNewline -Path (Join-Path $env:UNBROWSE_HOME 'owner.token') -Value 'owner-secret'
function Fail($why) { Write-Error "FAIL: $why" -ErrorAction Continue; & $bin agent-user remove --yes 2>$null; exit 1 }

& $bin agent-user install --yes; if ($LASTEXITCODE) { Fail 'install' }
$u = Get-LocalUser -Name 'unbrowse-agent' -ErrorAction SilentlyContinue; if (-not $u) { Fail 'no user' }
$admins = Get-LocalGroupMember -SID 'S-1-5-32-544' | Where-Object { $_.Name -like '*\unbrowse-agent' }
if ($admins) { Fail 'the agent user is an Administrator' }
& $bin agent-user status; if ($LASTEXITCODE) { Fail 'status found something of the owner''s the agent user can read' }
$token = Join-Path $env:UNBROWSE_HOME 'owner.token'
& $bin agent-user run -- powershell -NoProfile -Command "if (`$env:USERNAME -ne 'unbrowse-agent') { exit 4 }; if (-not `$env:UNBROWSE_AGENT_TOKEN) { exit 3 }; try { Get-Content -ErrorAction Stop '$token' | Out-Null; exit 5 } catch { exit 0 }"
if ($LASTEXITCODE) { Fail "run as the agent user: exit $LASTEXITCODE (3: no token, 4: not the agent user, 5: read owner.token)" }
& $bin agent-user remove --yes; if ($LASTEXITCODE) { Fail 'remove' }
if (Get-LocalUser -Name 'unbrowse-agent' -ErrorAction SilentlyContinue) { Fail 'the user is still there' }
Remove-Item -Recurse -Force $env:UNBROWSE_HOME
Write-Output 'AGENT_USER_E2E_PASSED'
