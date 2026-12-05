param([string] $FlutterHeaders, [switch] $RequireGpuDecode, [switch] $RequireTrueColor)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$visualStudio = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $visualStudio) { throw 'Visual Studio MSVC x64 and Windows SDK are required.' }
Import-Module (Join-Path $visualStudio 'Common7/Tools/Microsoft.VisualStudio.DevShell.dll')
Enter-VsDevShell -VsInstallPath $visualStudio -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64'

$output = Join-Path $root 'target/mf-h264-tests'
$null = New-Item -ItemType Directory -Path $output -Force
Push-Location -LiteralPath $output
try {
    $test = Join-Path $root 'native/windows/mf_h264_test.cpp'
    $surface = Join-Path $root 'native/windows/capture_surface.cpp'
    & cl.exe /nologo /EHsc /std:c++17 /W4 /WX /DNOMINMAX $test $surface /Fe:mf_h264_test.exe /link mfplat.lib mfuuid.lib ole32.lib strmiids.lib d3d11.lib dxgi.lib d3dcompiler.lib
    if ($LASTEXITCODE) { throw 'Media Foundation test build failed.' }
    & .\mf_h264_test.exe
    if ($LASTEXITCODE) { throw 'Media Foundation test failed.' }
    if ($FlutterHeaders) {
        $test = Join-Path $root 'native/windows/gpu_preview_test.cpp'
        $renderer = Join-Path $root 'apps/desktop/windows/runner/gpu_preview.cpp'
        $headers = Join-Path $root 'crates/nexdesk-ffi/include'
        & cl.exe /nologo /EHsc /std:c++17 /W4 /WX /DNOMINMAX "/I$FlutterHeaders" "/I$headers" $test $renderer /Fe:gpu_preview_test.exe /link d3d11.lib dxgi.lib d3dcompiler.lib user32.lib
        if ($LASTEXITCODE) { throw 'D3D11 shader test build failed.' }
        & .\gpu_preview_test.exe
        if ($LASTEXITCODE) { throw 'D3D11 shader test failed.' }

        $decoderTest = Join-Path $root 'native/windows/mf_decode_test.cpp'
        $decoder = Join-Path $root 'native/windows/mf_decode.cpp'
        $encoder = Join-Path $root 'native/windows/mf_h264.cpp'
        $fixture = Join-Path $root 'crates/nexdesk-media/fixtures/windows-openh264-sdr-1080p.h264'
        $metrics = Join-Path $output 'mf-decode-1080p.csv'
        & cl.exe /nologo /EHsc /O2 /std:c++17 /W4 /WX /DNOMINMAX "/I$FlutterHeaders" "/I$headers" $decoderTest $decoder $encoder $surface $renderer /Fe:mf_decode_test.exe /link mfplat.lib mfuuid.lib ole32.lib strmiids.lib d3d11.lib dxgi.lib dxguid.lib d3dcompiler.lib user32.lib
        if ($LASTEXITCODE) { throw 'Media Foundation decoder test build failed.' }
        $decodeArguments = @($fixture, $metrics)
        if ($RequireGpuDecode) { $decodeArguments += '--require-gpu' }
        & .\mf_decode_test.exe @decodeArguments
        if ($LASTEXITCODE) { throw 'Media Foundation decoder test failed.' }

        $trueColorTest = Join-Path $root 'native/windows/nvenc_444_test.cpp'
        $nvenc = Join-Path $root 'native/windows/nvenc_444.cpp'
        $nvdec = Join-Path $root 'native/windows/nvdec_444.cpp'
        $trueColorMetrics = Join-Path $output 'nvenc-444-1080p.csv'
        & cl.exe /nologo /EHsc /O2 /std:c++17 /W4 /WX /DNOMINMAX "/I$FlutterHeaders" "/I$headers" $trueColorTest $nvenc $nvdec $decoder $encoder $surface $renderer /Fe:nvenc_444_test.exe /link mfplat.lib mfuuid.lib ole32.lib strmiids.lib d3d11.lib dxgi.lib dxguid.lib d3dcompiler.lib user32.lib
        if ($LASTEXITCODE) { throw 'NVIDIA true-color test build failed.' }
        $trueColorArguments = @($trueColorMetrics)
        if ($RequireTrueColor) { $trueColorArguments += '--require' }
        & .\nvenc_444_test.exe @trueColorArguments
        if ($LASTEXITCODE) { throw 'NVIDIA true-color test failed.' }
    }
} finally {
    Pop-Location
}
