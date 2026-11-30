# Screenshots

Every screen on a desktop and on a phone, in your browser's color scheme. The containers are a made-up online shop
and a few tools (`e2e/demo/`), run through ten days of updates, a bad deploy, OOM kills and a failed backup by
`mise run screenshots`, which retakes these.

## Status

What needs attention first, every container's health over time, and the latest problems and changes.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/status-desktop-dark.webp">
  <img src="screenshots/status-desktop-light.webp" alt="Status on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/status-phone-dark.webp">
  <img src="screenshots/status-phone-light.webp" alt="Status on a phone" width="24%">
</picture>

## Containers

Every tracked container: status, problems, restarts, image and version, a newer image pulled but not running, the
grade of its configuration, and how it is confined. On a phone the grid scrolls sideways.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/containers-desktop-dark.webp">
  <img src="screenshots/containers-desktop-light.webp" alt="Containers on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/containers-phone-dark.webp">
  <img src="screenshots/containers-phone-light.webp" alt="Containers on a phone" width="24%">
</picture>

## A container

Its problems, the facts, its timeline and its events: here the API of the shop, through a deploy that looped until
it was fixed, a configuration change and an image update.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-desktop-dark.webp">
  <img src="screenshots/container-desktop-light.webp" alt="A container on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-phone-dark.webp">
  <img src="screenshots/container-phone-light.webp" alt="A container on a phone" width="24%">
</picture>

### Its configuration

The audit and every setting: a CI runner with the Docker socket, as root, without limits.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-config-desktop-dark.webp">
  <img src="screenshots/container-config-desktop-light.webp" alt="A container's configuration on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-config-phone-dark.webp">
  <img src="screenshots/container-config-phone-light.webp" alt="A container's configuration on a phone" width="24%">
</picture>

### Its images

The images it has run, each with a pin to go back to.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-images-desktop-dark.webp">
  <img src="screenshots/container-images-desktop-light.webp" alt="A container's images on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/container-images-phone-dark.webp">
  <img src="screenshots/container-images-phone-light.webp" alt="A container's images on a phone" width="24%">
</picture>

## Events

Everything that happened, newest first, by severity and kind.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/events-desktop-dark.webp">
  <img src="screenshots/events-desktop-light.webp" alt="Events on a desktop" width="72%">
</picture>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/events-phone-dark.webp">
  <img src="screenshots/events-phone-light.webp" alt="Events on a phone" width="24%">
</picture>
