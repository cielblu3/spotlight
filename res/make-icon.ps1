# Regenerates app.ico (a white magnifier on a blue rounded tile) at every size Windows asks for.
Add-Type -AssemblyName System.Drawing
$sizes = 16,20,24,32,48,64,256
$pngs = foreach ($s in $sizes) {
  $b = New-Object Drawing.Bitmap $s,$s
  $g = [Drawing.Graphics]::FromImage($b); $g.SmoothingMode = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'
  $r = $s * 0.44
  $p = New-Object Drawing.Drawing2D.GraphicsPath
  $e = $s - 0.5
  $p.AddArc(0,0,$r,$r,180,90); $p.AddArc($e-$r,0,$r,$r,270,90); $p.AddArc($e-$r,$e-$r,$r,$r,0,90); $p.AddArc(0,$e-$r,$r,$r,90,90); $p.CloseFigure()
  $br = New-Object Drawing.Drawing2D.LinearGradientBrush ([Drawing.PointF]::new(0,0)),([Drawing.PointF]::new(0,$s)),([Drawing.Color]::FromArgb(58,160,255)),([Drawing.Color]::FromArgb(0,84,190))
  $g.FillPath($br,$p)
  $pen = New-Object Drawing.Pen ([Drawing.Color]::White),([Math]::Max(1.6,$s*0.085)); $pen.StartCap='Round'; $pen.EndCap='Round'
  $g.DrawEllipse($pen,$s*0.23,$s*0.23,$s*0.38,$s*0.38)
  $g.DrawLine($pen,$s*0.565,$s*0.565,$s*0.76,$s*0.76)
  $g.Dispose(); $m = New-Object IO.MemoryStream; $b.Save($m,'Png'); ,$m.ToArray()
}
$o = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter $o
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$off = 6 + 16*$sizes.Count
for ($i=0; $i -lt $sizes.Count; $i++) {
  $d = if ($sizes[$i] -ge 256) {0} else {$sizes[$i]}
  $w.Write([byte]$d); $w.Write([byte]$d); $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]32)
  $w.Write([uint32]$pngs[$i].Length); $w.Write([uint32]$off); $off += $pngs[$i].Length
}
foreach ($x in $pngs) { $w.Write([byte[]]$x) }
[IO.File]::WriteAllBytes("$PSScriptRoot\app.ico",$o.ToArray())
