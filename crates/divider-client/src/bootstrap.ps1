# Divider bootstrap for Windows hosts (specs/007 contracts/bootstrap-windows.md).
# Run as `powershell -EncodedCommand` from cmd or PowerShell, whichever is the SSH
# server's default shell; the encoded command must stay under cmd's 8191 characters,
# hence the short names. Comment lines and indentation are stripped before encoding,
# so no line of code may start with a hash. Stdin and stdout are raw byte streams:
# the request and the payload are read byte-exactly, so nothing reads ahead into the
# frames that follow, and markers go out unbuffered.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$o = [Console]::OpenStandardOutput()
$i = [Console]::OpenStandardInput()
function Say([string]$m) {
  $b = [Text.Encoding]::UTF8.GetBytes("DIVIDER1 $m`n")
  $o.Write($b, 0, $b.Length)
  $o.Flush()
}
function Bad { Say 'ERROR bad install request'; exit 1 }
try {
  $a = $env:PROCESSOR_ARCHITEW6432
  if (-not $a) { $a = $env:PROCESSOR_ARCHITECTURE }
  Say "HELLO Windows $a no no"
  # The request line, one byte at a time.
  $s = New-Object IO.MemoryStream
  while (($c = $i.ReadByte()) -ne 10) { if ($c -lt 0) { exit 1 }; $s.WriteByte($c) }
  $f = [Text.Encoding]::UTF8.GetString($s.ToArray()).TrimEnd("`r").Split(' ')
  $ok = '^[0-9A-Za-z][0-9A-Za-z._-]*$'
  if ($f.Count -ne 5 -or $f[3] -ne 'files' -or $f[0] -notmatch $ok -or $f[1] -notmatch '^\d+$') { Bad }
  $size = [int64]$f[1]
  $parts = @()
  $t = [int64]0
  foreach ($p in $f[4].Split(',')) {
    $n, $l = $p.Split(':')
    if ($n -notmatch $ok -or $l -notmatch '^\d+$') { Bad }
    $parts += ,@($n, [int64]$l)
    $t += [int64]$l
  }
  if ($t -ne $size) { Bad }
  $root = Join-Path $env:USERPROFILE '.divider\bin'
  $bin = Join-Path $root $f[0]
  if (@($parts | ? { -not (Test-Path -LiteralPath (Join-Path $bin $_[0])) }).Count -eq 0) { Say PRESENT } else {
    [void][IO.Directory]::CreateDirectory($root)
    # Leftovers of transfers killed hard.
    gci -LiteralPath $root -Filter '.tmp.*' -Force | ? { $_.LastWriteTime -lt (Get-Date).AddMinutes(-10) } | ri -Recurse -Force -ea 0
    $tmp = Join-Path $root ".tmp.$PID"
    [void][IO.Directory]::CreateDirectory($tmp)
    Say SEND
    $h = [Security.Cryptography.SHA256]::Create()
    $buf = New-Object byte[] 65536
    $got = [int64]0
    foreach ($p in $parts) {
      $w = [IO.File]::Create((Join-Path $tmp $p[0]))
      $left = $p[1]
      while ($left -gt 0) {
        $r = $i.Read($buf, 0, [int][Math]::Min([int64]65536, $left))
        if ($r -le 0) { break }
        $w.Write($buf, 0, $r)
        [void]$h.TransformBlock($buf, 0, $r, $null, 0)
        $left -= $r
        $got += $r
      }
      $w.Close()
    }
    [void]$h.TransformFinalBlock($buf, 0, 0)
    if ($got -ne $size) { Say "ERROR transfer incomplete: $got of $size bytes (disk full?)"; exit 1 }
    if ((-join ($h.Hash | % { $_.ToString('x2') })) -ne $f[2]) { Say 'ERROR checksum mismatch'; exit 1 }
    # A concurrent installer may have won the rename.
    try { [IO.Directory]::Move($tmp, $bin) } catch {
      ri -LiteralPath $tmp -Recurse -Force -ea 0
      if (-not (Test-Path -LiteralPath (Join-Path $bin 'divider.exe'))) { Say "ERROR cannot install $bin"; exit 1 }
    }
    Say INSTALLED
  }
  # No redirection: the proxy inherits this process's standard handles, so
  # frames flow between sshd and the proxy without PowerShell in between.
  $x = New-Object Diagnostics.ProcessStartInfo (Join-Path $bin 'divider.exe'), 'proxy --stdio'
  $x.UseShellExecute = $false
  $x.WorkingDirectory = $env:USERPROFILE
  $q = [Diagnostics.Process]::Start($x)
  $q.WaitForExit()
  exit $q.ExitCode
} catch {
  Say ('ERROR ' + ($_.Exception.Message -replace '[\r\n]+', ' '))
  exit 1
}
