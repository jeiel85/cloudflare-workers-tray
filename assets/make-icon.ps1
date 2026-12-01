# 앱 아이콘 원본(1024px PNG)을 그린다. 이후 `npx tauri icon assets/icon-source.png`로 각 크기를 만든다.
Add-Type -AssemblyName System.Drawing
$size = 1024
$bmp = New-Object System.Drawing.Bitmap $size, $size
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.SmoothingMode = 'AntiAlias'
$g.Clear([System.Drawing.Color]::Transparent)

$r = 220; $m = 48; $w = $size - 2 * $m
$path = New-Object System.Drawing.Drawing2D.GraphicsPath
$path.AddArc($m, $m, $r, $r, 180, 90)
$path.AddArc($m + $w - $r, $m, $r, $r, 270, 90)
$path.AddArc($m + $w - $r, $m + $w - $r, $r, $r, 0, 90)
$path.AddArc($m, $m + $w - $r, $r, $r, 90, 90)
$path.CloseFigure()
$bg = [System.Drawing.Drawing2D.LinearGradientBrush]::new([System.Drawing.Point]::new(0, 0), [System.Drawing.Point]::new($size, $size), [System.Drawing.Color]::FromArgb(255, 251, 146, 60), [System.Drawing.Color]::FromArgb(255, 219, 39, 119))
$g.FillPath($bg, $path)

# 심박(펄스) 선
$pen = [System.Drawing.Pen]::new([System.Drawing.Color]::White, 72)
$pen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round; $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round; $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
$pts = @(
  [System.Drawing.PointF]::new(210, 560),
  [System.Drawing.PointF]::new(380, 560),
  [System.Drawing.PointF]::new(460, 360),
  [System.Drawing.PointF]::new(570, 700),
  [System.Drawing.PointF]::new(650, 500),
  [System.Drawing.PointF]::new(814, 500)
)
$g.DrawLines($pen, [System.Drawing.PointF[]]$pts)

# 상태 점
$dot = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(255, 34, 197, 94))
$g.FillEllipse([System.Drawing.Brushes]::White, 700, 170, 180, 180)
$g.FillEllipse($dot, 730, 200, 120, 120)

$out = Join-Path $PSScriptRoot 'icon-source.png'
$bmp.Save($out, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
Write-Output $out
