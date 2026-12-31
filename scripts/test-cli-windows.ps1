# Run with the Backplane-eCAD CLI and the released KiCad CLI, in that order.
$ErrorActionPreference = "Stop"
$driver = Join-Path $PSScriptRoot "../test/parity/paired_cli.py"
if ($env:PYTHON) {
    & $env:PYTHON $driver @args
} else {
    & py -3 $driver @args
}
exit $LASTEXITCODE
