# Extrait les durées des connexions à partir du journal du service, y compris après un redémarrage.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Journal)

$ErrorActionPreference = 'Stop'
$phases = 'transport_accepte', 'appairage_verifie', 'demande', 'ecran_pret', 'premiere_image_encodee'
$enCours = @{}
$moteur = 0

function Publier-Mesure([string]$Numero, [hashtable]$Instants) {
    $absentes = @($phases | Where-Object { !$Instants.ContainsKey($_) })
    $etat = 'Complète'
    if ($absentes.Count) {
        $etat = 'Incomplète'
    } else {
        for ($i = 1; $i -lt $phases.Length; $i++) {
            if ($Instants[$phases[$i]] -lt $Instants[$phases[$i - 1]]) {
                $etat = 'Horloge incohérente'
                break
            }
        }
    }
    [pscustomobject]@{
        Moteur = $moteur
        Connexion = $Numero
        État = $etat
        PhasesManquantes = $absentes -join ', '
        AuthentificationMs = if ($etat -eq 'Complète') { $Instants.appairage_verifie - $Instants.transport_accepte }
        RequêteMs = if ($etat -eq 'Complète') { $Instants.demande - $Instants.appairage_verifie }
        ÉcranMs = if ($etat -eq 'Complète') { $Instants.ecran_pret - $Instants.demande }
        VidéoMs = if ($etat -eq 'Complète') { $Instants.premiere_image_encodee - $Instants.ecran_pret }
        TotalMs = if ($etat -eq 'Complète') { $Instants.premiere_image_encodee - $Instants.transport_accepte }
    }
}

$partage = [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete
$fichier = [IO.File]::Open((Resolve-Path -LiteralPath $Journal).Path, 'Open', 'Read', $partage)
try {
    $lecteur = [IO.StreamReader]::new($fichier)
    while ($null -ne ($ligne = $lecteur.ReadLine())) {
        if ($ligne -match '^\d{4}-\d{2}-\d{2} [\d:.]+ Moteur lancé \(') {
            foreach ($numero in $enCours.Keys) { Publier-Mesure $numero $enCours[$numero] }
            $enCours.Clear()
            $moteur++
        } elseif ($ligne -match '^Connexion (\d+) (\w+) unix_ms=(\d+)$') {
            $numero = $Matches[1]
            $phase = $Matches[2]
            $instant = [long]$Matches[3]
            if ($phase -notin $phases) { continue }
            if (!$enCours.ContainsKey($numero)) { $enCours[$numero] = @{} }
            if ($enCours[$numero].ContainsKey($phase)) { throw "Phase répétée pour la connexion $numero, moteur $moteur." }
            $enCours[$numero][$phase] = $instant
            if ($phase -eq 'premiere_image_encodee') {
                Publier-Mesure $numero $enCours[$numero]
                $enCours.Remove($numero)
            }
        }
    }
} finally {
    $fichier.Dispose()
}
foreach ($numero in $enCours.Keys) { Publier-Mesure $numero $enCours[$numero] }
