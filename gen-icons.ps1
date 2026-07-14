# One-off icon generator (not part of the plugin runtime). Produces the two
# static state images the manifest references: images/icon.png (unmuted) and
# images/icon-muted.png (muted). Run once; output is checked in as a normal
# asset, not regenerated on every key event.
Add-Type -AssemblyName System.Drawing

function New-Icon([string]$OutPath, [bool]$Muted) {
    $size = 144
    $bmp = New-Object System.Drawing.Bitmap $size, $size
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit

    $bg = if ($Muted) { [System.Drawing.Color]::FromArgb(255, 70, 30, 30) } else { [System.Drawing.Color]::FromArgb(255, 30, 45, 70) }
    $g.Clear($bg)

    $accent = if ($Muted) { [System.Drawing.Color]::FromArgb(255, 220, 80, 80) } else { [System.Drawing.Color]::FromArgb(255, 90, 160, 240) }
    $accentBrush = New-Object System.Drawing.SolidBrush $accent

    # Speaker body (triangle + rect)
    $pts = @(
        New-Object System.Drawing.Point (44, 54)
        New-Object System.Drawing.Point (62, 54)
        New-Object System.Drawing.Point (86, 34)
        New-Object System.Drawing.Point (86, 110)
        New-Object System.Drawing.Point (62, 90)
        New-Object System.Drawing.Point (44, 90)
    )
    $g.FillPolygon($accentBrush, $pts)

    $pen = New-Object System.Drawing.Pen $accent, 6
    $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round

    if ($Muted) {
        $g.DrawLine($pen, 96, 52, 122, 92)
        $g.DrawLine($pen, 122, 52, 96, 92)
    } else {
        $rect1 = New-Object System.Drawing.Rectangle (96, 44, 24, 56)
        $g.DrawArc($pen, $rect1, -60, 120)
        $rect2 = New-Object System.Drawing.Rectangle (104, 30, 40, 84)
        $g.DrawArc($pen, $rect2, -50, 100)
    }

    $g.Save()
    $bmp.Save($OutPath, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose(); $accentBrush.Dispose(); $pen.Dispose()
}

$imagesDir = Join-Path $PSScriptRoot 'com.soomfonappvolume.sdPlugin\images'
New-Icon -OutPath (Join-Path $imagesDir 'icon.png') -Muted $false
New-Icon -OutPath (Join-Path $imagesDir 'icon-muted.png') -Muted $true
Write-Output "Icons written to $imagesDir"
