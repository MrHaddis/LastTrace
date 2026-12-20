# LastTrace for macOS

[简体中文](README.zh-CN.md) · [Project home](../README.md) · [MIT License](../LICENSE)

Apple silicon (ARM64) only. Extract the archive and open `LastTrace.app`. The interface supports Simplified Chinese and English and follows the system language. The app is not notarized; macOS may block it on first launch.

## Uninstall

1. Search for an app and expand its row to reveal it in Finder, or select multiple apps for batch uninstall.
2. Review your selection. Eligible app bundles go to the macOS Trash. LastTrace does not remove running or protected apps or request elevation.
3. After verified removal, review leftovers matched by the app’s exact bundle identifier. Nothing is selected by default, and LastTrace never empties the Trash.

For apps that install privileged helpers, system extensions, or services, use the vendor's uninstaller. LastTrace does not emulate Windows registry-based force removal.

## What the estimates include

LastTrace measures logical file sizes inside the app bundle, not APFS space reclaimed. External libraries and data outside the bundle are not included. The bundle creation date is only an estimate of the install date.
