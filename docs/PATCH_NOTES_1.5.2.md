# AmericasM 1.5.2

[Download AmericasM Setup for Windows](https://github.com/Vonsek/AmericasM/releases/download/v1.5.2/AmericasM-Setup.exe)

## Players

- Fixed a crash just after entering the world. The client now skips references to characters the game has already removed. [#26](https://github.com/Vonsek/AmericasM/issues/26)
- VODKA now looks for DLSS and FSR beside `vodka.exe`. The launcher also uses VODKA's mouse input setting so the camera keeps responding when the multiplayer interface opens. [#28](https://github.com/Vonsek/AmericasM/pull/28)
- The client now recognizes more singleplayer data folders when it checks where multiplayer can write settings. [#29](https://github.com/Vonsek/AmericasM/pull/29)

### If VODKA asks for configure.cmd

Save `game-dir.txt` next to `AmericasM.exe`. On the first line, enter the full path to the folder containing `game_scarlett_master.exe`. Leave out the file name and quotation marks. Save the file and start AmericasM again. [#30](https://github.com/Vonsek/AmericasM/issues/30)

## Server owners

These packages include the HTTPS server directory fix from the 1.5.1 server hotfix. You can skip the separate patch.
