[CmdletBinding()]
param([Parameter(Mandatory)][int]$Processus, [int]$Port)
$ErrorActionPreference = 'Stop'
# TIME_WAIT appartient au noyau après fermeture et ne possède plus le PID du serveur.
$tcp = @(Get-NetTCPConnection)
$actives = @($tcp | Where-Object { $_.OwningProcess -eq $Processus })
$p = Get-Process -Id $Processus
[ordered]@{
    handles = $p.HandleCount
    prive = $p.PrivateMemorySize64
    resident = $p.WorkingSet64
    ecoutes = @($actives | Where-Object State -eq Listen).Count
    etablies = @($actives | Where-Object State -eq Established).Count
    attente_tcp = @($tcp | Where-Object { $Port -gt 0 -and $_.State -eq 'TimeWait' -and ($_.LocalPort -eq $Port -or $_.RemotePort -eq $Port) }).Count
} | ConvertTo-Json -Compress
