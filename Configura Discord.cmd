@echo off
rem Saves the public Discord Application ID in .local\discord.json (no token, no password).
powershell -NoProfile -ExecutionPolicy Bypass -Command "$id = (Read-Host 'Application ID pubblico di Kass (Invio per disattivare)').Trim(); if ($id -and $id -notmatch '^\d{17,22}$') { Write-Host 'ID non valido: usa Application ID, non il token del bot.'; exit 1 }; $dir = Join-Path '%~dp0' '.local'; [IO.Directory]::CreateDirectory($dir) | Out-Null; $json = [ordered]@{ enabled = [bool]$id; application_id = $id; image_key = 'kass_logo' } | ConvertTo-Json; [IO.File]::WriteAllText((Join-Path $dir 'discord.json'), $json); Write-Host 'Configurazione salvata. Con Discord desktop e Kass aperti, si collega automaticamente.'"
pause
