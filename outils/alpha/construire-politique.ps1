#Requires -Version 7.6
[CmdletBinding()]
param([string[]]$Binaires, [string]$Certificat, [string]$Dossier, [version]$Version)
$ErrorActionPreference = 'Stop'
# Charger la bibliothèque système dans PowerShell 7. Le chargement automatique
# de ConfigCI utilise autrement le processus de compatibilité historique.
$module = Join-Path $env:windir 'System32/WindowsPowerShell/v1.0/Modules/ConfigCI/ConfigCI.psd1'
Import-Module -Name $module -SkipEditionCheck -ErrorAction Stop
foreach ($nom in 'Set-CIPolicyIdInfo','Set-CIPolicyVersion','Add-SignerRule','ConvertFrom-CIPolicy') {
    if ((Get-Command $nom -ErrorAction Stop).CommandType -ne 'Cmdlet') {
        throw 'Les commandes ConfigCI natives sont requises pour la compilation.'
    }
}
# Seule la génération de règles a lieu sur la machine de compilation.
$modele = Join-Path $env:windir 'schemas/CodeIntegrity/ExamplePolicies/SmartAppControl.xml'
if ((Get-FileHash $modele).Hash -ne '08259FC12A123C3E63025B5D804981AE94D709593EE385D0ADE1D638ABF16C79') {
    throw 'La révision du modèle Microsoft doit être vérifiée.'
}
$reference = [xml](Get-Content -LiteralPath $modele -Raw)
$copie = Join-Path $Dossier 'modele.xml'
[IO.File]::Copy($modele,$copie)
$xml = Join-Path $Dossier 'Accio.xml'
# SHA-256 Authenticode de chaque image PE fournie par le manifeste.
# WinTrust exclut la table des signatures et la somme de contrôle du format PE.
Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
public static class EmpreinteImageAccio {
    [DllImport("wintrust.dll", SetLastError=true, CharSet=CharSet.Unicode, ExactSpelling=true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern bool CryptCATAdminAcquireContext2(out IntPtr ctx, IntPtr systeme, string algorithme, IntPtr politique, uint options);
    [DllImport("wintrust.dll", SetLastError=true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern bool CryptCATAdminCalcHashFromFileHandle2(IntPtr ctx, SafeFileHandle fichier, ref uint taille, [Out] byte[] resultat, uint options);
    [DllImport("wintrust.dll")]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern bool CryptCATAdminReleaseContext(IntPtr ctx, uint options);

    public static string Lire(string chemin) {
        using (var flux = File.OpenRead(chemin)) {
            IntPtr contexte;
            if (!CryptCATAdminAcquireContext2(out contexte, IntPtr.Zero, "SHA256", IntPtr.Zero, 0))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            try {
                byte[] hash = new byte[32];
                uint n = (uint)hash.Length;
                if (!CryptCATAdminCalcHashFromFileHandle2(contexte, flux.SafeFileHandle, ref n, hash, 0))
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                if (n != hash.Length) throw new InvalidDataException("Empreinte SHA-256 incomplète.");
                return Convert.ToHexString(hash);
            } finally { CryptCATAdminReleaseContext(contexte, 0); }
        }
    }
}
'@
$images = foreach ($binaire in $Binaires) {
    $f = Get-Item -LiteralPath $binaire
    if ($f.Extension -notin '.dll','.exe' -or ($f.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Image du mode utilisateur attendue pour $($f.Name)."
    }
    $flux = [IO.File]::OpenRead($f.FullName)
    try {
        $pe = [Reflection.PortableExecutable.PEReader]::new($flux)
        try {
            $entete = $pe.PEHeaders.PEHeader
            if (!$entete -or $entete.Subsystem -notin 'WindowsGui','WindowsCui') {
                throw "Image PE du mode utilisateur attendue pour $($f.Name)."
            }
            [EmpreinteImageAccio]::Lire($f.FullName)
        } finally { $pe.Dispose() }
    } finally { $flux.Dispose() }
}
if (!$images) { throw 'Aucun binaire de livraison.' }
[IO.File]::Copy($copie,$xml)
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
# Les sept composants actuels s’exécutent tous en mode utilisateur.
# Aucune autorisation de chargement dans le noyau, aucun chemin générique.
$ns = $doc.DocumentElement.NamespaceURI
$dest = $doc.SiPolicy.SelectSingleNode("*[local-name()='FileRules']")
$cible = @($doc.SiPolicy.SigningScenarios.SigningScenario | Where-Object Value -eq 12)
if (!$dest -or $cible.Count -ne 1) { throw 'Structure des règles inattendue.' }
$groupe = $cible[0].ProductSigners.SelectSingleNode("*[local-name()='FileRulesRef']")
if (!$groupe) { $groupe = $cible[0].ProductSigners.AppendChild($doc.CreateElement('FileRulesRef',$ns)) }
foreach ($hash in ($images | Sort-Object -Unique)) {
    $idRegle = 'ID_ALLOW_ACCIO_' + $hash
    $allow = $doc.CreateElement('Allow',$ns)
    $allow.SetAttribute('ID',$idRegle)
    $allow.SetAttribute('Hash',$hash)
    [void]$dest.AppendChild($allow)
    $ref = $doc.CreateElement('FileRuleRef',$ns)
    $ref.SetAttribute('RuleID',$idRegle)
    [void]$groupe.AppendChild($ref)
}
$doc.Save($xml)
ConvertFrom-CIPolicy -XmlFilePath $xml -BinaryFilePath (Join-Path $Dossier 'Accio.cip') | Out-Null
