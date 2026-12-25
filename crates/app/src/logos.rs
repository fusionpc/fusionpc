//! The logos of the programs on the Catalog tab, bundled so a program that is not on this PC still
//! shows its own: each is the maker's site or repository icon, made 256 pixels square by
//! `tools/fetch_logos.py` (see THIRD-PARTY-NOTICES.md). Programs without one here show their
//! category's glyph. Generated from the catalog; one line per logo.

/// The logo of a catalog program as PNG bytes, by its winget id (in any case).
pub fn of(id: &str) -> Option<&'static [u8]> {
    Some(match id.to_lowercase().as_str() {
        "7zip.7zip" => include_bytes!("../assets/logos/7zip.7zip.png"),
        "9nksqgp7f2nh" => include_bytes!("../assets/logos/9NKSQGP7F2NH.png"),
        "adobe.acrobat.reader.64-bit" => {
            include_bytes!("../assets/logos/Adobe.Acrobat.Reader.64-bit.png")
        }
        "amazon.corretto.21.jdk" => include_bytes!("../assets/logos/Amazon.Corretto.21.JDK.png"),
        "amir1376.abdownloadmanager" => {
            include_bytes!("../assets/logos/amir1376.ABDownloadManager.png")
        }
        "anki.anki" => include_bytes!("../assets/logos/Anki.Anki.png"),
        "anthropic.claude" => include_bytes!("../assets/logos/Anthropic.Claude.png"),
        "anthropic.claudecode" => include_bytes!("../assets/logos/Anthropic.ClaudeCode.png"),
        "antibodysoftware.wiztree" => {
            include_bytes!("../assets/logos/AntibodySoftware.WizTree.png")
        }
        "anydesk.anydesk" => include_bytes!("../assets/logos/AnyDesk.AnyDesk.png"),
        "anysphere.cursor" => include_bytes!("../assets/logos/Anysphere.Cursor.png"),
        "artcraft.artcraft" => include_bytes!("../assets/logos/ArtCraft.ArtCraft.png"),
        "artcraft.cadcraft" => include_bytes!("../assets/logos/ArtCraft.CadCraft.png"),
        "artcraft.craftanything" => include_bytes!("../assets/logos/ArtCraft.CraftAnything.png"),
        "artcraft.deckcraft" => include_bytes!("../assets/logos/ArtCraft.DeckCraft.png"),
        "artcraft.designcraft" => {
            include_bytes!("../assets/logos/ArtCraft.DesignCraft.png")
        }
        "artcraft.effectcraft" => include_bytes!("../assets/logos/ArtCraft.EffectCraft.png"),
        "artcraft.figcraft" => include_bytes!("../assets/logos/ArtCraft.FigCraft.png"),
        "artcraft.filmcraft" => include_bytes!("../assets/logos/ArtCraft.FilmCraft.png"),
        "artcraft.gridcraft" => include_bytes!("../assets/logos/ArtCraft.GridCraft.png"),
        "artcraft.lightcraft" => {
            include_bytes!("../assets/logos/ArtCraft.LightCraft.png")
        }
        "artcraft.materialcraft" => include_bytes!("../assets/logos/ArtCraft.MaterialCraft.png"),
        "artcraft.pdfcraft" => {
            include_bytes!("../assets/logos/ArtCraft.PdfCraft.png")
        }
        "artcraft.photocraft" => include_bytes!("../assets/logos/ArtCraft.PhotoCraft.png"),
        "artcraft.soundcraft" => {
            include_bytes!("../assets/logos/ArtCraft.SoundCraft.png")
        }
        "artcraft.texturecraft" => include_bytes!("../assets/logos/ArtCraft.TextureCraft.png"),
        "artcraft.vectorcraft" => {
            include_bytes!("../assets/logos/ArtCraft.VectorCraft.png")
        }
        "artcraft.wordcraft" => include_bytes!("../assets/logos/ArtCraft.WordCraft.png"),
        "astral-sh.uv" => include_bytes!("../assets/logos/astral-sh.uv.png"),
        "audacity.audacity" => include_bytes!("../assets/logos/Audacity.Audacity.png"),
        "autohotkey.autohotkey" => include_bytes!("../assets/logos/AutoHotkey.AutoHotkey.png"),
        "bitwarden.bitwarden" => include_bytes!("../assets/logos/Bitwarden.Bitwarden.png"),
        "blenderfoundation.blender" => {
            include_bytes!("../assets/logos/BlenderFoundation.Blender.png")
        }
        "brave.brave" => include_bytes!("../assets/logos/Brave.Brave.png"),
        "bruno.bruno" => include_bytes!("../assets/logos/Bruno.Bruno.png"),
        "calibre.calibre" => include_bytes!("../assets/logos/calibre.calibre.png"),
        "charlesmilette.translucenttb" => {
            include_bytes!("../assets/logos/CharlesMilette.TranslucentTB.png")
        }
        "cloudflare.warp" => include_bytes!("../assets/logos/Cloudflare.Warp.png"),
        "clsid2.mpc-hc" => include_bytes!("../assets/logos/clsid2.mpc-hc.png"),
        "codesector.teracopy" => include_bytes!("../assets/logos/CodeSector.TeraCopy.png"),
        "crystaldewworld.crystaldiskinfo" => {
            include_bytes!("../assets/logos/CrystalDewWorld.CrystalDiskInfo.png")
        }
        "crystaldewworld.crystaldiskmark" => {
            include_bytes!("../assets/logos/CrystalDewWorld.CrystalDiskMark.png")
        }
        "deskflow.deskflow" => include_bytes!("../assets/logos/Deskflow.Deskflow.png"),
        "devolutions.unigetui" => include_bytes!("../assets/logos/Devolutions.UniGetUI.png"),
        "digitalscholar.zotero" => include_bytes!("../assets/logos/DigitalScholar.Zotero.png"),
        "discord.discord" => include_bytes!("../assets/logos/Discord.Discord.png"),
        "docker.dockerdesktop" => include_bytes!("../assets/logos/Docker.DockerDesktop.png"),
        "dotpdn.paintdotnet" => include_bytes!("../assets/logos/dotPDN.PaintDotNet.png"),
        "dropbox.dropbox" => include_bytes!("../assets/logos/Dropbox.Dropbox.png"),
        "eclipseadoptium.temurin.21.jre" => {
            include_bytes!("../assets/logos/EclipseAdoptium.Temurin.21.JRE.png")
        }
        "electronicarts.eadesktop" => {
            include_bytes!("../assets/logos/ElectronicArts.EADesktop.png")
        }
        "element.element" => include_bytes!("../assets/logos/Element.Element.png"),
        "ente-io.auth-desktop" => include_bytes!("../assets/logos/ente-io.auth-desktop.png"),
        "epicgames.epicgameslauncher" => {
            include_bytes!("../assets/logos/EpicGames.EpicGamesLauncher.png")
        }
        "eset.nod32" => include_bytes!("../assets/logos/ESET.Nod32.png"),
        "filescommunity.files" => include_bytes!("../assets/logos/FilesCommunity.Files.png"),
        "flux.flux" => include_bytes!("../assets/logos/flux.flux.png"),
        "gimp.gimp.3" => include_bytes!("../assets/logos/GIMP.GIMP.3.png"),
        "giorgiotani.peazip" => include_bytes!("../assets/logos/Giorgiotani.Peazip.png"),
        "git.git" => include_bytes!("../assets/logos/Git.Git.png"),
        "gitextensionsteam.gitextensions" => {
            include_bytes!("../assets/logos/GitExtensionsTeam.GitExtensions.png")
        }
        "github.cli" => include_bytes!("../assets/logos/GitHub.cli.png"),
        "github.githubdesktop" => include_bytes!("../assets/logos/GitHub.GitHubDesktop.png"),
        "gog.galaxy" => include_bytes!("../assets/logos/GOG.Galaxy.png"),
        "golang.go" => include_bytes!("../assets/logos/GoLang.Go.png"),
        "google.chrome" => include_bytes!("../assets/logos/Google.Chrome.png"),
        "google.googledrive" => include_bytes!("../assets/logos/Google.GoogleDrive.png"),
        "greenshot.greenshot" => include_bytes!("../assets/logos/Greenshot.Greenshot.png"),
        "guru3d.afterburner" => include_bytes!("../assets/logos/Guru3D.Afterburner.png"),
        "handbrake.handbrake" => include_bytes!("../assets/logos/HandBrake.HandBrake.png"),
        "idrix.veracrypt" => include_bytes!("../assets/logos/IDRIX.VeraCrypt.png"),
        "inkscape.inkscape" => include_bytes!("../assets/logos/Inkscape.Inkscape.png"),
        "irfanskiljan.irfanview" => include_bytes!("../assets/logos/IrfanSkiljan.IrfanView.png"),
        "jamsoftware.treesize.free" => {
            include_bytes!("../assets/logos/JAMSoftware.TreeSize.Free.png")
        }
        "jandedobbeleer.ohmyposh" => include_bytes!("../assets/logos/JanDeDobbeleer.OhMyPosh.png"),
        "jetbrains.toolbox" => include_bytes!("../assets/logos/JetBrains.Toolbox.png"),
        "joplin.joplin" => include_bytes!("../assets/logos/Joplin.Joplin.png"),
        "kde.krita" => include_bytes!("../assets/logos/KDE.Krita.png"),
        "keepassxcteam.keepassxc" => include_bytes!("../assets/logos/KeePassXCTeam.KeePassXC.png"),
        "kitware.cmake" => include_bytes!("../assets/logos/Kitware.CMake.png"),
        "klocman.bulkcrapuninstaller" => {
            include_bytes!("../assets/logos/Klocman.BulkCrapUninstaller.png")
        }
        "librewolf.librewolf" => include_bytes!("../assets/logos/LibreWolf.LibreWolf.png"),
        "m2team.nanazip" => include_bytes!("../assets/logos/M2Team.NanaZip.png"),
        "malwarebytes.adwcleaner" => include_bytes!("../assets/logos/Malwarebytes.AdwCleaner.png"),
        "malwarebytes.malwarebytes" => {
            include_bytes!("../assets/logos/Malwarebytes.Malwarebytes.png")
        }
        "microsoft.directx" => include_bytes!("../assets/logos/Microsoft.DirectX.png"),
        "microsoft.dotnet.desktopruntime.8" => {
            include_bytes!("../assets/logos/Microsoft.DotNet.DesktopRuntime.8.png")
        }
        "microsoft.dotnet.desktopruntime.9" => {
            include_bytes!("../assets/logos/Microsoft.DotNet.DesktopRuntime.9.png")
        }
        "microsoft.onedrive" => include_bytes!("../assets/logos/Microsoft.OneDrive.png"),
        "microsoft.powershell" => include_bytes!("../assets/logos/Microsoft.PowerShell.png"),
        "microsoft.powertoys" => include_bytes!("../assets/logos/Microsoft.PowerToys.png"),
        "microsoft.sysinternals.processexplorer" => {
            include_bytes!("../assets/logos/Microsoft.Sysinternals.ProcessExplorer.png")
        }
        "microsoft.teams" => include_bytes!("../assets/logos/Microsoft.Teams.png"),
        "microsoft.visualstudio.community" => {
            include_bytes!("../assets/logos/Microsoft.VisualStudio.Community.png")
        }
        "microsoft.visualstudiocode" => {
            include_bytes!("../assets/logos/Microsoft.VisualStudioCode.png")
        }
        "microsoft.windowsterminal" => {
            include_bytes!("../assets/logos/Microsoft.WindowsTerminal.png")
        }
        "minitool.partitionwizard.free" => {
            include_bytes!("../assets/logos/MiniTool.PartitionWizard.Free.png")
        }
        "mozilla.firefox" => include_bytes!("../assets/logos/Mozilla.Firefox.png"),
        "mozilla.thunderbird" => include_bytes!("../assets/logos/Mozilla.Thunderbird.png"),
        "neovim.neovim" => include_bytes!("../assets/logos/Neovim.Neovim.png"),
        "notepad++.notepad++" => include_bytes!("../assets/logos/Notepad++.Notepad++.png"),
        "notion.notion" => include_bytes!("../assets/logos/Notion.Notion.png"),
        "obsidian.obsidian" => include_bytes!("../assets/logos/Obsidian.Obsidian.png"),
        "obsproject.obsstudio" => include_bytes!("../assets/logos/OBSProject.OBSStudio.png"),
        "onlyoffice.desktopeditors" => {
            include_bytes!("../assets/logos/ONLYOFFICE.DesktopEditors.png")
        }
        "openai.codex" => include_bytes!("../assets/logos/OpenAI.Codex.png"),
        "openjs.nodejs.lts" => include_bytes!("../assets/logos/OpenJS.NodeJS.LTS.png"),
        "openwhispersystems.signal" => {
            include_bytes!("../assets/logos/OpenWhisperSystems.Signal.png")
        }
        "opera.opera" => include_bytes!("../assets/logos/Opera.Opera.png"),
        "oracle.virtualbox" => include_bytes!("../assets/logos/Oracle.VirtualBox.png"),
        "parsec.parsec" => include_bytes!("../assets/logos/Parsec.Parsec.png"),
        "peterpawlowski.foobar2000" => {
            include_bytes!("../assets/logos/PeterPawlowski.foobar2000.png")
        }
        "playnite.playnite" => include_bytes!("../assets/logos/Playnite.Playnite.png"),
        "pnpm.pnpm" => include_bytes!("../assets/logos/pnpm.pnpm.png"),
        "postman.postman" => include_bytes!("../assets/logos/Postman.Postman.png"),
        "proton.protonauthenticator" => {
            include_bytes!("../assets/logos/Proton.ProtonAuthenticator.png")
        }
        "proton.protondrive" => include_bytes!("../assets/logos/Proton.ProtonDrive.png"),
        "proton.protonpass" => include_bytes!("../assets/logos/Proton.ProtonPass.png"),
        "proton.protonvpn" => include_bytes!("../assets/logos/Proton.ProtonVPN.png"),
        "python.python.3.14" => include_bytes!("../assets/logos/Python.Python.3.14.png"),
        "qbittorrent.qbittorrent" => include_bytes!("../assets/logos/qBittorrent.qBittorrent.png"),
        "rufus.rufus" => include_bytes!("../assets/logos/Rufus.Rufus.png"),
        "rustlang.rust.msvc" => include_bytes!("../assets/logos/Rustlang.Rust.MSVC.png"),
        "sharex.sharex" => include_bytes!("../assets/logos/ShareX.ShareX.png"),
        "slacktechnologies.slack" => include_bytes!("../assets/logos/SlackTechnologies.Slack.png"),
        "spotify.spotify" => include_bytes!("../assets/logos/Spotify.Spotify.png"),
        "starship.starship" => include_bytes!("../assets/logos/Starship.Starship.png"),
        "sublimehq.sublimetext.4" => include_bytes!("../assets/logos/SublimeHQ.SublimeText.4.png"),
        "sumatrapdf.sumatrapdf" => include_bytes!("../assets/logos/SumatraPDF.SumatraPDF.png"),
        "sylikc.jpegview" => include_bytes!("../assets/logos/sylikc.JPEGView.png"),
        "tailscale.tailscale" => include_bytes!("../assets/logos/Tailscale.Tailscale.png"),
        "teamviewer.teamviewer" => include_bytes!("../assets/logos/TeamViewer.TeamViewer.png"),
        "telegram.telegramdesktop" => {
            include_bytes!("../assets/logos/Telegram.TelegramDesktop.png")
        }
        "thedocumentfoundation.libreoffice" => {
            include_bytes!("../assets/logos/TheDocumentFoundation.LibreOffice.png")
        }
        "ubisoft.connect" => include_bytes!("../assets/logos/Ubisoft.Connect.png"),
        "valve.steam" => include_bytes!("../assets/logos/Valve.Steam.png"),
        "videolan.vlc" => include_bytes!("../assets/logos/VideoLAN.VLC.png"),
        "vivaldi.vivaldi" => include_bytes!("../assets/logos/Vivaldi.Vivaldi.png"),
        "voidtools.everything" => include_bytes!("../assets/logos/voidtools.Everything.png"),
        "vscodium.vscodium" => include_bytes!("../assets/logos/VSCodium.VSCodium.png"),
        "windirstat.windirstat" => include_bytes!("../assets/logos/WinDirStat.WinDirStat.png"),
        "winmerge.winmerge" => include_bytes!("../assets/logos/WinMerge.WinMerge.png"),
        "winsiderss.systeminformer" => {
            include_bytes!("../assets/logos/WinsiderSS.SystemInformer.png")
        }
        "xbmcfoundation.kodi" => include_bytes!("../assets/logos/XBMCFoundation.Kodi.png"),
        "xp8bx2dwv7tf50" => include_bytes!("../assets/logos/XP8BX2DWV7TF50.png"),
        "xp9k931fwbp5v5" => include_bytes!("../assets/logos/XP9K931FWBP5V5.png"),
        "xpdnzjfncr1b07" => include_bytes!("../assets/logos/XPDNZJFNCR1B07.png"),
        "xpfd23m0l795kd" => include_bytes!("../assets/logos/XPFD23M0L795KD.png"),
        "xpfnzkwn35kd6z" => include_bytes!("../assets/logos/XPFNZKWN35KD6Z.png"),
        "yarn.yarn" => include_bytes!("../assets/logos/Yarn.Yarn.png"),
        "zedindustries.zed" => include_bytes!("../assets/logos/ZedIndustries.Zed.png"),
        "zoom.zoom" => include_bytes!("../assets/logos/Zoom.Zoom.png"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_logo_is_a_png_of_a_catalog_program() {
        let catalog = fusionpc_core::install::catalog();
        let mut found = 0;
        for program in &catalog.programs {
            if let Some(bytes) = of(&program.id) {
                assert!(bytes.starts_with(b"\x89PNG"), "{}", program.id);
                found += 1;
            }
        }
        // Every bundled logo belongs to a catalog program.
        let files = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/logos"))
            .map(|dir| dir.count())
            .unwrap_or(0);
        assert_eq!(found, files);
        assert_eq!(found, 152);
        assert!(of("No.Such.Program").is_none());
        // Every ArtCraft app in the catalog shows its own icon, except the Launcher: its icon is the
        // ArtCraft mark, whose terms (craft-launcher docs/brand/LICENSE-brand.txt) allow it only
        // inside ArtCraft's own repository and the Launcher, so it shows its category's glyph.
        for program in catalog
            .programs
            .iter()
            .filter(|p| p.id.starts_with("ArtCraft.") && p.id != "ArtCraft.CraftLauncher")
        {
            assert!(of(&program.id).is_some(), "{} has no logo", program.id);
        }
    }
}
