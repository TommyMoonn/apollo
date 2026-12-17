# Windows performance decisions

Measured 17 December 2026 on Windows x64 with disposable inputs. These observations guide the cache, clipboard and Settings choices. They are not CI timing thresholds.

## Frame Capture preview history

Keep the full 48-image history for the selected source only. On a source change, keep the last valid image of the previous editor and discard its neighboring pixels. This bounds extra history to 47 images across editors. Total memory still grows with one required image per visited source. Opening Settings or switching operations on the same source preserves the warm history.

| Policy | Working set after warm-up / revisit, KiB | Return time, upper median / max, microseconds | Cache hits |
| --- | ---: | ---: | ---: |
| 48 per file | 1,100,284 / 1,100,340 | 13.7 / 89.5 | 20 of 20 |
| Last image per inactive file | 28,424 / 28,480 | 2.2 / 34.2 | 20 of 20 |

A debug media harness opened 20 distinct temporary source identities, scheduled 48 positions per file at 40 ms intervals and settled each with a unique 720 x 405 BGRA allocation. It kept all editors alive and revisited 1,880 ms on each after all were inactive. The Windows process started at about 4,800 KiB in both runs. The roughly 1,047 MiB reduction closely matches 940 released buffers. The return measurement covers scheduling and pixel availability. It excludes GPUI, GPU textures and actual media decoding. One pass per policy establishes the memory difference and preserved hits, not a reliable speedup. A neighboring step after reopening can require decoding again. The application regression reopens a queue entry, checks retained pixels and submillisecond selection, then steps using the cached irregular timing index.

## Copy frame

Use PNG compression level 1 for the clipboard pipe. Leave file export unchanged. On a release harness using FFmpeg 7.0.2 and Apollo's full-resolution decoder, level 1 saved 196 ms at 4K and 694 ms at 8K on the median run. The larger intermediate PNG is discarded after decoding.

| Source | Compression | Median / slowest ms | PNG bytes | Peak harness working set, bytes |
| --- | --- | ---: | ---: | ---: |
| 3840 x 2160 | default | 584 / 599 | 583,013 | 73,072,640 |
| 3840 x 2160 | 1 | 388 / 404 | 738,790 | 72,056,832 |
| 7680 x 4320 | default | 2,236 / 2,446 | 2,237,408 | 275,308,544 |
| 7680 x 4320 | 1 | 1,542 / 1,777 | 2,819,418 | 275,283,968 |

Three runs per setting in interleaved order timed process launch through PNG decode. Peak working set excludes the FFmpeg child and native clipboard publication. Each input was a one-frame ARGB test pattern with alpha 128 and a 90-degree display matrix. Both settings yielded swapped dimensions, matching Apollo RGBA hashes and byte-for-byte equality against direct FFmpeg RGBA output, including alpha. All outputs fit the existing pipe allowance and the 256 MiB decoded limit. Content complexity affects compression. This does not measure native paste or predict results for every codec.

## Startup and Settings

Keep selected-theme enumeration and eager Settings controls. A temporary direct lookup validated a known custom ID, checked the canonical filename and parsed the selected file. It saved at most half a millisecond in median warm resolution and did not consistently improve first draw or Settings. Enumeration preserves exact case, reserved names and warnings. Control construction took under 0.5 ms at the median and is included in root time. Deferring it would add work to the first interaction for little potential startup benefit. No lazy control implementation was shipped or timed.

The release app launched with Geist, a saved custom dark variant, the built-in light slot, standard bounds and 4 or 1,000 valid custom files. The probe invoked the Settings navigation handler after initial placement. All values are milliseconds. Launch includes process creation through initial draw. Draw spans first root render through window open completion. Settings spans navigation to the next frame callback after rendering Settings. Gallery spans the same navigation through a frame after background catalog settlement. Font setup overlaps preference and theme resolution.

| Files | Lookup | Launch | Fonts | Saved theme | Root | Controls | Draw | Settings | Gallery |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | scan | 218.48 | 13.39 | 0.75 | 0.70 | 0.25 | 13.08 | 13.91 | 20.90 |
| 4 | direct | 228.68 | 11.77 | 0.59 | 1.20 | 0.48 | 15.40 | 17.94 | 29.08 |
| 1,000 | scan | 111.78 | 6.03 | 0.99 | 0.40 | 0.19 | 7.68 | 11.87 | 195.56 |
| 1,000 | direct | 132.93 | 6.03 | 0.49 | 0.63 | 0.23 | 6.23 | 13.04 | 199.00 |

Warm medians use three launches per cell after one initial launch per combination. The first process took 1,351 ms to first draw. The first large catalog took 254 ms to draw and 5,849 ms to populate. To reduce order bias, a second series used a newly copied profile per launch, alternating lookup order. These are cold-profile proxies. Windows file and font caches were not flushed.

| Fresh files | Lookup | Launch median / max | Saved theme median | Settings median / max | Gallery median / max |
| ---: | --- | ---: | ---: | ---: | ---: |
| 4 | scan | 202 / 235 | 2.24 | 31 / 44 | 44 / 44 |
| 4 | direct | 228 / 264 | 3.36 | 29 / 38 | 54 / 78 |
| 1,000 | scan | 231 / 426 | 6.21 | 22 / 29 | 8,321 / 14,502 |
| 1,000 | direct | 306 / 607 | 3.57 | 27 / 33 | 7,383 / 9,974 |

Three samples per cell, on a shared machine with substantial variability. Compare within each catalog size. Frame callbacks are proxies for presentation and exclude physical input latency. The direct prototype covered valid files only. Both paths still loaded the complete gallery asynchronously. The slow first gallery load remains. The measurements precede the change to show reload progress inside the existing Reload button.


On Windows, verify automatic and manual theme reload with a slow catalog. The existing Reload button should show its busy spinner, keep its accessible name and recover on completion. Keep the system switch and theme rails in place. Preserve genuine warnings and action failures. In a 1,000-file native check, the button stayed 71 x 30 px and the switch stayed 48 x 30 px with zero displacement as the catalog populated.

## Integrated Windows release walkthrough

On 17 December 2026, Apollo 0.8.1 at `ba6ee39` ran with isolated profiles, the Windows x64 Cargo release build and FFmpeg/FFprobe 7.0.2. Windows UI Automation drove native dialogs and controls. The original audit MKV was 94,276 bytes, 2.023 seconds, with 48 H.264 frames at 320 × 180 and two mono AAC tracks. All 15 checked copies of the first input matched its SHA-256.

| Completed export | FFprobe result | Duration (s) |
| --- | --- | ---: |
| Audio Mix MP4 | 320 × 180 H.264, 48 frames and one mono AAC track | 2.048 |
| Audio Extract MKA | First mono AAC track, 88 audio frames, no video | 2.066 |
| Remux MKV | 320 × 180 H.264, 48 frames and both mono AAC tracks | 2.066 |
| CPU Upscale MP4 | 3840 × 2160 H.264, 49 frames and both mono AAC tracks | 2.043 |
| Frame Capture PNG at zero | One 320 × 180 PNG frame | — |

The 4K encode had one more decoded frame than the source. The input audio starts 23 ms before video. A standalone FFmpeg encode reproduced 49 frames at 24 fps and reported one duplicate and zero drops. Apollo leaves frame synchronization to FFmpeg. Four Remux runs produced the base name and suffixes (1) through (3), all with three streams. A separate run preserved the SHA-256 of a file occupying the requested name and published a three-stream (1) instead.

At 420 × 680, a two-file picker selection opened Queue. Start became available after inspection. The first Move up and last Move down exposed neither enabled state nor Invoke. Both mixes completed after explicit Start, each with H.264 and one AAC stream. At 1040 × 680, a broken replacement blocked the batch and left the original Remux draft editable. A valid subsequent selection did not clear the failed entry. Retry after a held FFprobe timed out exposed both tracks without another picker visit.

With the pair absent, Home offered Retry and Settings opened. Adding the pair and retrying recovered Home. On Intel UHD Graphics both one-frame NVENC probes failed to load nvcuda.dll. Explicit NVIDIA disabled Start with guidance to choose Auto or CPU. Auto exposed CRF and explicit CPU completed the 4K export. **The earlier on-demand discovery change remains rolled back by request.** The launch log showed one inventory and both codec probes on Home before audio intake. CPU and audio sessions still incur this work. The zero-query and independent codec goals remain exceptions. A working NVIDIA encode and a build with NVENC omitted remain unverified.

A separate release session used a disposable wrapper that advertised only libx264 and forwarded encoding to the pinned FFmpeg. Its log showed one inventory call, zero NVENC probes and one libx264 encode. Auto completed, and FFprobe confirmed 3840 × 2160 H.264 and both AAC tracks. This simulated CPU-only inventory without changing the encoder binary.

### Responsiveness and settlement

Three paired runs used the same 1040 × 680 release executable on a USB SSD. Each pair used a fresh profile and new copies of the clip, then immediately relaunched with that profile and those files. This approximates cold profile access. Windows caches stayed intact, so true cold boot remains unmeasured. The table gives median / slowest milliseconds unless marked otherwise. Measurements include UI Automation delivery and polling. The controls are proxies for actionable frames, with no measurement of physical input or display latency.

| Observation | Fresh profile | Warm relaunch |
| --- | ---: | ---: |
| Launch to enabled Open files | 798 / 906 | 542 / 612 |
| Picker item invocation to editable Filename stem | 875 / 923 | 530 / 779 |
| Picker item invocation to enabled Start | 1,032 / 1,128 | 654 / 1,104 |
| Editable filename to enabled Start | 157 / 205 | 124 / 325 |
| 4K Upscale Start to active Cancel job | 55 / 69 | 42 / 57 |
| Start to first determinate Job progress | 4,845 / 6,641 | 4,287 / 6,526 |
| Tab and Enter from Keep to Cancelled | 661 / 1,263 | 445 / 631 |
| Apollo peak working set before close, MiB | 121.61 / 121.62 | 121.18 / 121.59 |

The picker measurements include dialog dismissal and inspection. The editable interval isolates the remaining wait after the form appears. Switching to Upscale used Auto with CPU fallback. The active control appeared several seconds before measured progress. Standalone FFmpeg also emitted several progress updates at frame zero. Peak working set excludes child processes. All six cancellations left only the two inputs. Confirming Exit during processing also left only inputs and no matching FFmpeg child. Allowing processing to finish while the dialog was open preserved the published file.

The original audit at `711e409` measured only the optional inventory and two runtime probes. Repeating those commands five times gave 1,293 / 1,351 ms warm versus 1,307 / 1,841 ms originally. These are separate process timings. The earlier startup experiment measured initial draw with custom catalogs, and the preview experiment measured retained debug harness memory. Neither gives a comparable baseline for the controls or whole-app peaks above. Treat these observations as a baseline for future runs.

One separate Audio Mix run during verification took 3,290 ms to Open files and 4,848 ms from selection to Start. This outlier is outside the paired sample. Seven optimized readiness tests exercised held reads, independent progress, stale results, removal and shutdown. No mapped network share was available to repeat the stalled-folder scenario in a native window. Multiple display scales, live IME composition, screen reader speech and simultaneous shell launches during a network stall remain unverified.
