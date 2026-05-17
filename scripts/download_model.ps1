# 下载文章推荐的 zh-14M INT8 流式模型
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$ModelsDir = Join-Path $Root "models"
$Name = "sherpa-onnx-streaming-zipformer-zh-14M-2023-02-23"
$Url = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/$Name.tar.bz2"
$Tar = Join-Path $ModelsDir "model.tar.bz2"
$OutDir = Join-Path $ModelsDir $Name

New-Item -ItemType Directory -Force -Path $ModelsDir | Out-Null

if (Test-Path (Join-Path $OutDir "tokens.txt")) {
    Write-Host "模型已存在: $OutDir"
    exit 0
}

Write-Host "下载 $Url ..."
Invoke-WebRequest -Uri $Url -OutFile $Tar

Write-Host "解压..."
tar -xjf $Tar -C $ModelsDir
Remove-Item $Tar -Force

Write-Host "完成: $OutDir"
