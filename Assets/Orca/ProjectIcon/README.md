# apple-maps-cli project icon

![Coral location pin over a folded river map](icon.png)

The [original SVG master](../../maps-glass.svg) supplies both the project README
logo and the transparent Orca avatar. A coral glass pin casts a small shadow over
the river crossing. The cream street changes direction at each fold, and the
bright rim follows the upper-left lighting of the Weather CLI mark.

At 24 and 32 px the centered pin and accordion fold kept the map outline clearer
than a flat diamond or an offset pin on an open sheet. The final PNG was reviewed
on light and dark backgrounds at 16, 24, 32, 64, 128 and 256 px.

## Render

From the repository root, use librsvg's `rsvg-convert` to export the master
directly. Keep the background transparent and the 256 × 256 PNG below 256 KiB.

```sh
rsvg-convert -w 256 -h 256 Assets/maps-glass.svg -o Assets/Orca/ProjectIcon/icon.png
test "$(wc -c < Assets/Orca/ProjectIcon/icon.png)" -lt 262144
```

## Upload to Orca

Run from the registered repository root. Confirm the project path in the list,
then apply the PNG and check the avatar in the Orca sidebar.

```sh
orca-bridge projects list
orca-bridge projects icon apply "path:$PWD" --file Assets/Orca/ProjectIcon/icon.png
```
