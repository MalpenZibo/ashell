+++
title = "Privacy"
weight = 9
+++

Privacy is the module of what is listening or watching: the `privacy` item.
The built-in `privacy` zone shows it, and today's ashell layout puts that zone
between the clock and the status. It has no options, and its `[privacy]`
table no keys.

## Items

| Item | Shows | Empty when | States | `notable` when | Opens |
| ---- | ----- | ---------- | ------ | -------------- | ----- |
| `privacy` | an icon for each of the screen being shared, the camera and the microphone in use, in the warning's colour | none of them is in use | `screenshare`, `camera`, `microphone` | always | the zone's |

{{ <picture name="privacy/privacy-items" alt="The privacy item with the screen shared, the camera and the microphone all in use" width="145" height="95" /> }}

The screen and the microphone are followed through PipeWire: without it they
read as unused, while the connection is tried again. The camera is followed
on the `/dev/video*` devices.
