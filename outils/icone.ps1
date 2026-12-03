# Icône Windows d'Accio PC (ressources/accio-pc.ico), tirée de l'icône de l'appli iPhone
# (dépôt moonlight-ios-bureau, Limelight/Images.xcassets/AppIcon.appiconset/AppIcon.png,
# 1024 × 1024) : même foyer, même flamme, coins arrondis.
#
#   pwsh -File outils/icone.ps1 -Source <AppIcon.png>
#
# Tailles 16 à 256 px. Jusqu'à 64 px : images 32 bits (BMP avec transparence), lues par toutes
# les parties de Windows ; 256 px : PNG, comme le fait Windows lui-même.

[CmdletBinding()]
param(
    [Parameter(Mandatory)][string] $Source,
    [string] $Sortie = (Join-Path (Split-Path $PSScriptRoot -Parent) 'ressources\accio-pc.ico')
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$tailles = 16, 20, 24, 32, 40, 48, 64, 256
$image = [Drawing.Bitmap]::new($Source)
if ($image.Width -ne $image.Height) { throw "Image carrée attendue : $Source" }

function New-Rendu([int] $taille) {
    $b = [Drawing.Bitmap]::new($taille, $taille, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($b)
    $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.Clear([Drawing.Color]::Transparent)
    # Coins arrondis : rayon de 22 % du côté
    $r = $taille * 0.22
    $chemin = [Drawing.Drawing2D.GraphicsPath]::new()
    $chemin.AddArc(0, 0, 2 * $r, 2 * $r, 180, 90)
    $chemin.AddArc($taille - 2 * $r, 0, 2 * $r, 2 * $r, 270, 90)
    $chemin.AddArc($taille - 2 * $r, $taille - 2 * $r, 2 * $r, 2 * $r, 0, 90)
    $chemin.AddArc(0, $taille - 2 * $r, 2 * $r, 2 * $r, 90, 90)
    $chemin.CloseFigure()
    $g.SetClip($chemin)
    $g.DrawImage($image, [Drawing.Rectangle]::new(0, 0, $taille, $taille))
    $g.Dispose()
    $b
}

function Get-Png([Drawing.Bitmap] $b) {
    $m = [IO.MemoryStream]::new()
    $b.Save($m, [Drawing.Imaging.ImageFormat]::Png)
    , $m.ToArray()
}

# Image d'icône 32 bits : en-tête BITMAPINFOHEADER (hauteur doublée), pixels BGRA de bas en haut,
# masque ET à zéro (la transparence vient du canal alpha)
function Get-Dib([Drawing.Bitmap] $b) {
    $n = $b.Width
    $m = [IO.MemoryStream]::new()
    $w = [IO.BinaryWriter]::new($m)
    $w.Write([int]40); $w.Write([int]$n); $w.Write([int](2 * $n)); $w.Write([int16]1); $w.Write([int16]32)
    $w.Write([int]0); $w.Write([int]0); $w.Write([int]0); $w.Write([int]0); $w.Write([int]0); $w.Write([int]0)
    for ($y = $n - 1; $y -ge 0; $y--) {
        for ($x = 0; $x -lt $n; $x++) {
            $c = $b.GetPixel($x, $y)
            $w.Write([byte]$c.B); $w.Write([byte]$c.G); $w.Write([byte]$c.R); $w.Write([byte]$c.A)
        }
    }
    $ligneMasque = [Math]::Ceiling($n / 32) * 4
    $w.Write([byte[]]::new($ligneMasque * $n))
    $w.Flush()
    , $m.ToArray()
}

$images = foreach ($t in $tailles) {
    $rendu = New-Rendu $t
    [byte[]] $donnees = if ($t -ge 256) { Get-Png $rendu } else { Get-Dib $rendu }
    $rendu.Dispose()
    [pscustomobject]@{ Taille = $t; Donnees = $donnees }
}
$image.Dispose()

$m = [IO.MemoryStream]::new()
$w = [IO.BinaryWriter]::new($m)
$w.Write([int16]0); $w.Write([int16]1); $w.Write([int16]$images.Count)
$decalage = 6 + 16 * $images.Count
foreach ($i in $images) {
    $cote = if ($i.Taille -ge 256) { 0 } else { $i.Taille }
    $w.Write([byte]$cote); $w.Write([byte]$cote); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([int16]1); $w.Write([int16]32); $w.Write([int]$i.Donnees.Length); $w.Write([int]$decalage)
    $decalage += $i.Donnees.Length
}
foreach ($i in $images) { $w.Write($i.Donnees) }
$w.Flush()
[IO.File]::WriteAllBytes($Sortie, $m.ToArray())
Write-Output "Icône écrite : $Sortie ($($m.Length) octets, $($tailles -join ', ') px)"
