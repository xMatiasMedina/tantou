param([string]$FilePath, [switch]$Cancel)
# Fills Tantou's open/save file dialog: sets the file name box (id 1148) and presses Open/Save (id 1) or Cancel (id 2).
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Msg {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, string l);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
}
"@
$AE = [System.Windows.Automation.AutomationElement]
$TS = [System.Windows.Automation.TreeScope]
function Find-ById($root, $id, $class) {
  $root.FindAll($TS::Descendants, (New-Object System.Windows.Automation.PropertyCondition($AE::AutomationIdProperty, $id))) |
    Where-Object { $_.Current.ClassName -eq $class } | Select-Object -First 1
}
$p = Get-Process tantou -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { 'no tantou process'; exit 1 }
$w = $AE::RootElement.FindFirst($TS::Children, (New-Object System.Windows.Automation.PropertyCondition($AE::ProcessIdProperty, $p.Id)))
$d = $w.FindFirst($TS::Children, (New-Object System.Windows.Automation.PropertyCondition($AE::ClassNameProperty, '#32770')))
if (-not $d) { 'no dialog open'; exit 1 }
"dialog: '$($d.Current.Name)'"
if ($Cancel) {
  $b = Find-ById $d '2' 'Button'
  [void][Msg]::PostMessage([IntPtr]$b.Current.NativeWindowHandle, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero); 'cancelled'; exit 0
}
$edit = Find-ById $d '1148' 'Edit'
[void][Msg]::SendMessage([IntPtr]$edit.Current.NativeWindowHandle, 0x000C, [IntPtr]::Zero, $FilePath)
Start-Sleep -Milliseconds 300
$ok = Find-ById $d '1' 'Button'
[void][Msg]::PostMessage([IntPtr]$ok.Current.NativeWindowHandle, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero)
"submitted $FilePath"
