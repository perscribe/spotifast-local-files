# Winget manifest templates

**Not submitted.** These files are templates. Spotifast Local Files is not in
winget, and nothing in this repository submits it.

To prepare a submission after a release is published:

1. Copy the three `.yaml` files to a new folder. Replace `@VERSION@` with the
   version, `@SHA256@` with the MSI's hash from `checksums.txt`, and
   `@PRODUCT_CODE@` with the MSI's product code, which changes every release.
   On a PC that has it installed:

   ```powershell
   Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -like 'Spotifast*' | Select-Object DisplayName, DisplayVersion, PSChildName
   ```

2. Check that `PackageName` and `Publisher` match what Windows shows under
   installed apps.
3. Run `winget validate --manifest FOLDER`, then try it with
   `winget install --manifest FOLDER` (this needs local manifests turned on in
   winget's settings, by an administrator).
4. A person can then open a pull request at
   [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs), under
   `manifests/p/perscribe/SpotifastLocalFiles/VERSION/`.
