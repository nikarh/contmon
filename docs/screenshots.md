# Screenshots

These are every screen of the UI on a desktop and on a phone, shown in your browser's color scheme. The containers
belong to a made-up online shop and a few tools (`e2e/demo/`). A demo takes them through ten days of updates, a bad
deploy, out-of-memory kills and a failed backup, and `mise run screenshots` runs it and retakes these screenshots.

## Status

The status page lists what needs attention first. Below that are every container's health over time and the latest
problems and changes.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/status-desktop-dark.webp">
  <img src="screenshots/status-desktop-light.webp" alt="Status on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/status-phone-dark.webp">
  <img src="screenshots/status-phone-light.webp" alt="Status on a phone" width="24%">
</picture>

## Containers

The containers page has a row for every tracked container. A row shows its status, problems, restarts, image and
version, whether a newer image has been pulled but isn't running yet, the grade of its configuration and how it is
confined. On a phone, the grid scrolls sideways.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/containers-desktop-dark.webp">
  <img src="screenshots/containers-desktop-light.webp" alt="Containers on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/containers-phone-dark.webp">
  <img src="screenshots/containers-phone-light.webp" alt="Containers on a phone" width="24%">
</picture>

## A container

A container's page shows its problems, a summary, its timeline and its events. This one is the shop's API, which went
through a deploy that looped until it was fixed, a configuration change and an image update.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-desktop-dark.webp">
  <img src="screenshots/container-desktop-light.webp" alt="A container on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-phone-dark.webp">
  <img src="screenshots/container-phone-light.webp" alt="A container on a phone" width="24%">
</picture>

### Its configuration

The Configuration tab shows the audit and every setting. This is a CI runner that mounts the Docker socket, runs as
root and has no limits.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-config-desktop-dark.webp">
  <img src="screenshots/container-config-desktop-light.webp" alt="A container's configuration on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-config-phone-dark.webp">
  <img src="screenshots/container-config-phone-light.webp" alt="A container's configuration on a phone" width="24%">
</picture>

### Its images

The Images tab lists every image the container has run, each with a pin to roll back to.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-images-desktop-dark.webp">
  <img src="screenshots/container-images-desktop-light.webp" alt="A container's images on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-images-phone-dark.webp">
  <img src="screenshots/container-images-phone-light.webp" alt="A container's images on a phone" width="24%">
</picture>

## Events

The events page lists everything that happened, newest first, and loads older events as you scroll. You can filter
it by severity and by kind. On a desktop they are in a grid, and clicking one opens it with its details, such as the
images before and after an update or the settings a configuration change changed. On a phone they are in a list
whose events unfold to show them.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/events-desktop-dark.webp">
  <img src="screenshots/events-desktop-light.webp" alt="Events on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/events-phone-dark.webp">
  <img src="screenshots/events-phone-light.webp" alt="Events on a phone" width="24%">
</picture>
