#Requires -Version 7.6
[CmdletBinding()]
param([string[]]$Binaires, [string]$Certificat, [string]$Dossier, [version]$Version)
$ErrorActionPreference = 'Stop'
# Seule la génération de règles a lieu sur la machine de compilation.
$modele = Join-Path $env:windir 'schemas/CodeIntegrity/ExamplePolicies/SmartAppControl.xml'
if ((Get-FileHash $modele).Hash -ne '08259FC12A123C3E63025B5D804981AE94D709593EE385D0ADE1D638ABF16C79') {
    throw 'La révision du modèle Microsoft doit être vérifiée.'
}
$reference = [xml](Get-Content -LiteralPath $modele -Raw)
$copie = Join-Path $Dossier 'modele.xml'
[IO.File]::Copy($modele,$copie)
$xml = Join-Path $Dossier 'Accio.xml'
$scan = Join-Path $Dossier 'binaires'
[void][IO.Directory]::CreateDirectory($scan)
try {
    for ($i = 0; $i -lt $Binaires.Count; $i++) {
        $nom = '{0}-{1}' -f $i,[IO.Path]::GetFileName($Binaires[$i])
        [IO.File]::Copy($Binaires[$i],(Join-Path $scan $nom))
    }
    $fichiersXml = Join-Path $Dossier 'empreintes.xml'
    New-CIPolicy -ScanPath $scan -Level Hash -UserPEs -NoShadowCopy -FilePath $fichiersXml -ErrorAction Stop | Out-Null
    [xml]$empreintes = Get-Content -LiteralPath $fichiersXml -Raw
    if (!@($empreintes.SiPolicy.FileRules.Allow | Where-Object Hash).Count) { throw 'Aucune empreinte de livraison.' }
    [IO.File]::Copy($copie,$xml)
} finally {
    foreach ($fichier in [IO.Directory]::GetFiles($scan)) { [IO.File]::Delete($fichier) }
    [IO.Directory]::Delete($scan)
}
[xml]$doc = Get-Content -LiteralPath $xml -Raw
$condition = @($doc.SiPolicy.Rules.Rule | Where-Object Option -eq 'Enabled:Conditional Windows Lockdown Policy')
if ($condition.Count -ne 1) { throw 'Structure du modèle inattendue.' }
$null = $condition[0].ParentNode.RemoveChild($condition[0])
$doc.Save($xml)
$id = '{CC854D44-FDBC-46B4-8A54-84A3D42940A1}'
Set-CIPolicyIdInfo -FilePath $xml -ResetPolicyID -PolicyName 'Accio PC - postes administrés' | Out-Null
[xml]$doc = Get-Content -LiteralPath $xml -Raw
$doc.SiPolicy.PolicyID = $id
$doc.SiPolicy.BasePolicyID = $id
$doc.Save($xml)
Set-CIPolicyVersion -FilePath $xml -Version $Version
# Clé propre à cet assemblage, utilisée uniquement pour signer son EXE final.
Add-SignerRule -FilePath $xml -CertificatePath $Certificat -User | Out-Null
[xml]$doc = Get-Content -LiteralPath $xml -Raw
if ($doc.SiPolicy.PolicyID -ne $id -or $doc.SiPolicy.BasePolicyID -ne $id -or
    $doc.SiPolicy.Rules.Rule.Option -notcontains 'Enabled:Intelligent Security Graph Authorization') {
    throw "Identité ou protections de la politique incorrectes ($($doc.SiPolicy.PolicyID), $($doc.SiPolicy.BasePolicyID))."
}
$options = @($reference.SiPolicy.Rules.Rule.Option | Where-Object { $_ -ne 'Enabled:Conditional Windows Lockdown Policy' })
if (Compare-Object $options @($doc.SiPolicy.Rules.Rule.Option)) { throw 'Les options diffèrent du modèle validé.' }
$nouveaux = @($doc.SiPolicy.Signers.Signer | Where-Object Name -eq 'Sffinx')
if ($nouveaux.Count -ne 1 -or $nouveaux[0].CertRoot.Type -ne 'TBS' -or
    !$nouveaux[0].CertRoot.Value) { throw 'Signataire de livraison inattendu.' }
# Importer uniquement les empreintes référencées dans chaque scénario de la livraison.
$ns = $doc.DocumentElement.NamespaceURI
$dest = $doc.SiPolicy.SelectSingleNode("*[local-name()='FileRules']")
$ids = @{}
foreach ($autorisation in $empreintes.SiPolicy.FileRules.Allow) {
    if (!$autorisation.Hash -or $autorisation.Hash -notmatch '^(?:[0-9A-Fa-f]{40}|[0-9A-Fa-f]{64})$') { throw 'Règle sans empreinte.' }
    $idRegle = 'ID_ALLOW_ACCIO_' + $ids.Count
    $ids.Add($autorisation.ID,$idRegle)
    $allow = $doc.CreateElement('Allow',$ns)
    $allow.SetAttribute('ID',$idRegle)
    $allow.SetAttribute('Hash',$autorisation.Hash)
    [void]$dest.AppendChild($allow)
}
foreach ($scenario in $empreintes.SiPolicy.SigningScenarios.SigningScenario) {
    $refs = @($scenario.ProductSigners.FileRulesRef.FileRuleRef | Where-Object RuleID)
    if (!$refs.Count) { continue }
    $cible = @($doc.SiPolicy.SigningScenarios.SigningScenario | Where-Object Value -eq $scenario.Value)
    if ($cible.Count -ne 1) { throw 'Scénario de signature inattendu.' }
    $groupe = $cible[0].ProductSigners.SelectSingleNode("*[local-name()='FileRulesRef']")
    if (!$groupe) { $groupe = $cible[0].ProductSigners.AppendChild($doc.CreateElement('FileRulesRef',$ns)) }
    foreach ($r in $refs) {
        if (!$ids.ContainsKey($r.RuleID)) { throw 'Référence sans empreinte.' }
        $ref = $doc.CreateElement('FileRuleRef',$ns)
        $ref.SetAttribute('RuleID',$ids[$r.RuleID])
        [void]$groupe.AppendChild($ref)
    }
}
$doc.Save($xml)
ConvertFrom-CIPolicy -XmlFilePath $xml -BinaryFilePath (Join-Path $Dossier 'Accio.cip') | Out-Null
