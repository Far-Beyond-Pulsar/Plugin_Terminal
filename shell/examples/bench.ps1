# Makes the benchmark's files in -Directory, then times the same work as
# bench.rs inside this running PowerShell (its start-up is not counted).
# Output is turned into text (Out-String) but not drawn, as in bench.rs.
param([Parameter(Mandatory)][string]$Directory)

New-Item -ItemType Directory -Force (Join-Path $Directory 'files') | Out-Null
1..2000 | ForEach-Object { Set-Content (Join-Path $Directory "files/file$_.txt") 'x' }
$lines = 1..200000 | ForEach-Object {
    if ($_ % 1000 -eq 0) { "line $_ has the needle" } else { "line $_ of an ordinary build log" }
}
Set-Content (Join-Path $Directory 'big.log') $lines
Set-Location $Directory

$cases = [ordered]@{
    'list 2,000 files'        = { Get-ChildItem files | Out-String }
    'print 200,000 lines'     = { Get-Content big.log | Out-String }
    'search 200,000 lines'    = { Select-String needle big.log | Out-String }
    'count matches in a pipe' = { (Get-Content big.log | Select-String needle).Count }
    'first 10 lines'          = { Get-Content big.log -TotalCount 10 | Out-String }
    'start a program'         = { cmd /c exit }
}
foreach ($case in $cases.GetEnumerator()) {
    $times = 1..5 | ForEach-Object { (Measure-Command $case.Value).TotalMilliseconds } | Sort-Object
    '{0,-26}{1,10:N1} ms' -f $case.Key, $times[2]
}
