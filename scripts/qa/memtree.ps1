param([string[]]$Names)
# Sums memory over every process started from the named executables, children included.
$all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, WorkingSetSize, PrivatePageCount
$roots = $all | Where-Object { $Names -contains $_.Name }
$ids = New-Object System.Collections.Generic.HashSet[int]
foreach ($r in $roots) { [void]$ids.Add([int]$r.ProcessId) }
do { $added = 0; foreach ($p in $all) { if (-not $ids.Contains([int]$p.ProcessId) -and $ids.Contains([int]$p.ParentProcessId)) { [void]$ids.Add([int]$p.ProcessId); $added++ } } } while ($added)
$tree = $all | Where-Object { $ids.Contains([int]$_.ProcessId) }
$tree | Group-Object Name | ForEach-Object { "{0} x{1}: WS {2:N0} MB, private {3:N0} MB" -f $_.Name, $_.Count, (($_.Group | Measure-Object WorkingSetSize -Sum).Sum / 1MB), (($_.Group | Measure-Object PrivatePageCount -Sum).Sum / 1MB) }
"TOTAL {0} processes: WS {1:N0} MB, private {2:N0} MB" -f $tree.Count, (($tree | Measure-Object WorkingSetSize -Sum).Sum / 1MB), (($tree | Measure-Object PrivatePageCount -Sum).Sum / 1MB)
