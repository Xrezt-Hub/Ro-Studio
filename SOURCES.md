# Research & Verification Sources (Cutoff: December 13, 2026)

## Official Roblox Studio Release Notes & Roadmap
- Roblox Studio Release Notes 750 (Dec 9, 2026): https://create.roblox.com/docs/updates/2026-12-07
- Roblox Studio Updates (Nov 30, 2026 — Audio Debugging Panel): https://create.roblox.com/docs/updates/2026-11-30
- Roblox Studio Updates (Nov 16, 2026 — TeleportAsync, HandleAdornment.DoubleSided): https://create.roblox.com/docs/updates/2026-11-16
- Roblox Creator Roadmap: https://create.roblox.com/roadmap

## Official Roblox DevForum Announcements & Recaps
- Release Notes for 750: https://devforum.roblox.com/t/release-notes-for-750/5025242
- Release Notes for 749: https://devforum.roblox.com/t/release-notes-for-749/5011481
- Weekly Recap (Dec 7–11, 2026): https://devforum.roblox.com/t/weekly-recap-december-7-december-11-2026/5027988
- Weekly Recap (Nov 16–20, 2026): https://devforum.roblox.com/t/weekly-recap-november-16%E2%80%9320-2026/4998199
- RDC 2026 Announcements: https://devforum.roblox.com/t/rdc26-what-we-announced/4865880
- Creator Roadmap 2026 Fall Update: https://devforum.roblox.com/t/creator-roadmap-2026-fall-update/4880208

## Primary Evidence in This Run
- User-uploaded reproduction video (`1000007034.mp4`), extracted frames `vid_16.png`–`vid_22.png` proving upright rigid-block drop into Baseplate under `AvatarJointUpgrade = Enabled` + `CharacterBreakJointsOnDeath = false`.
- Live unit & integration tests across `rostudio-core`, `rostudio-physics`, `rostudio-engine`, `rostudio-player`, `rostudio-render`, `rostudio-net`, and `rostudio`.
