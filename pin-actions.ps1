
$ErrorActionPreference = "Stop"

$pins = @{
    "actions/cache@v6" = "actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6"
    "actions/configure-pages@v6" = "actions/configure-pages@45bfe0192ca1faeb007ade9deae92b16b8254a0d # v6"
    "actions/upload-pages-artifact@v5" = "actions/upload-pages-artifact@fc324d3547104276b827a68afc52ff2a11cc49c9 # v5"
    "actions/deploy-pages@v5" = "actions/deploy-pages@368f82528645a54fb793d4d04e342629a3f51346 # v5"
    "dtolnay/rust-toolchain@stable" = "dtolnay/rust-toolchain@e3de266d830a87de7ef0d2a8fd0427848d6e58f1 # stable"
}

$files = Get-ChildItem ".github/workflows" -Filter "*.yml"

foreach ($file in $files) {
    $content = [System.IO.File]::ReadAllText($file.FullName)
    $updated = $content

    foreach ($old in $pins.Keys) {
        $updated = $updated.Replace($old, $pins[$old])
    }

    if ($updated -ne $content) {
        [System.IO.File]::WriteAllText(
            $file.FullName,
            $updated,
            [System.Text.UTF8Encoding]::new($false)
        )
        Write-Host "Updated $($file.Name)" -ForegroundColor Green
    }
}

