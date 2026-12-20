# Render the selected D30 prototype paths with Windows' built-in WPF renderer.
# Run from the repository root with Windows PowerShell -STA.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationCore
$source = Get-Content -Raw tools/prototypes/eve.html
$atlas = [IO.MemoryStream]::new()
function Write-IconRaster($nodes, $size, $units) {
    $visual = [Windows.Media.DrawingVisual]::new()
    $ctx = $visual.RenderOpen()
    $ctx.PushTransform([Windows.Media.ScaleTransform]::new($size / $units, $size / $units))
    foreach ($node in $nodes) {
        $brush = $null
        $pen = $null
        if ($node.fill -and $node.fill -ne 'none') {
            $brush = [Windows.Media.Brush]$node.fill
        }
        if ($node.stroke) {
            $width = if ($node.'stroke-width') { [double]$node.'stroke-width' } else { 1 }
            $pen = [Windows.Media.Pen]::new([Windows.Media.Brush]$node.stroke, $width)
            if ($units -eq 24) {
                $pen.StartLineCap = $pen.EndLineCap = $pen.LineJoin = 'Round'
            }
        }
        if ($node.LocalName -eq 'rect') {
            $rect = [Windows.Rect]::new($node.x, $node.y, $node.width, $node.height)
            $ctx.DrawRoundedRectangle($brush, $pen, $rect, $node.rx, $node.rx)
        } elseif ($node.LocalName -eq 'path') {
            $ctx.DrawGeometry($brush, $pen, [Windows.Media.Geometry]::Parse($node.d))
        } else { throw "Unexpected prototype element $($node.LocalName)" }
    }
    $ctx.Pop()
    $ctx.Close()
    $bitmap = [Windows.Media.Imaging.RenderTargetBitmap]::new($size, $size, 96, 96, [Windows.Media.PixelFormats]::Pbgra32)
    $bitmap.Render($visual)
    $rgba = [Windows.Media.Imaging.FormatConvertedBitmap]::new($bitmap, [Windows.Media.PixelFormats]::Bgra32, $null, 0)
    $data = [byte[]]::new($size * $size * 4)
    $rgba.CopyPixels($data, $size * 4, 0)
    for ($i = 0; $i -lt $data.Length; $i += 4) {
        if ($units -eq 48) {
            $atlas.WriteByte($data[$i + 2])
            $atlas.WriteByte($data[$i + 1])
            $atlas.WriteByte($data[$i])
        }
        $atlas.WriteByte($data[$i + 3])
    }
}
$glyphs = $source.Split([string[]]@('const glyphs = {'), 'None')[1]
foreach ($name in 'Editor','Files','Terminal') {
    if ($glyphs -notmatch "$name\s*:\s*'([^']+)'") { throw "Missing $name" }
    $svg = [xml]("<svg>" + $Matches[1] + "</svg>")
    foreach ($size in 16,32,64) { Write-IconRaster $svg.svg.ChildNodes $size 48 }
}
foreach ($name in 'close','min','max','restore','network','send','Agent','bell','check') {
    if ($source -cmatch ('\b' + $name + ':\s*"(M[^"]+)"')) {
        $svg = [xml]('<svg><path stroke="white" stroke-width="1.8" d="' + $Matches[1] + '"/></svg>')
        foreach ($size in 16,32) { Write-IconRaster $svg.svg.ChildNodes $size 24 }
    } else { throw "Missing $name" }
}
[IO.File]::WriteAllBytes((Join-Path $PWD 'desktop/src/win/icons.raw'), $atlas.ToArray())
