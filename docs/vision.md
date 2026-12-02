# Trellis OS — Vision

**Codename:** Zen Zero
**Tagline:** An operating system built on the world we want to see.

Trellis OS is a new operating system designed to run on anything we can create
a hardware controller for — from bare-metal microcontrollers up to full GUI
systems. The long-term mission is to make computers that do not become obsolete
on a manufacturer's schedule, and to revive old hardware that current software
has abandoned.

## Design Principles

These are the bedrock. Every architectural decision should be traceable back to
one of them.

### 1. Everything is a resource

A processor is a resource. A config file is a resource. Memory, storage,
networks, sensors, applications, user attention — all resources. The OS does not
distinguish between "system things" and "user things" at the conceptual level;
it manages resources, and everything else is built on top.

### 2. Resources can be shared

Resources are not locked away. They can be shared between users, applications,
and devices — with the sharing model made explicit, not implicit.

### 3. Not all resources can be trusted

Some resources are unreliable: a file on a failing disk, a sensor with noise, a
network peer that lies, a config file that changes underneath you. The system
must model *trust* as a first-class property of a resource, not an afterthought
bolted on with permissions.

### 4. Truth, accountability, and community

The OS should be built on the concepts we want to see in the world:

- **Truth** — the system should be legible. Users and operators should be able
  to understand what the system is doing and why.
- **Accountability** — actions have authors. When something happens, you can
  find out who or what did it.
- **Community** — the system serves its users collectively, not a single owner.
  Users are themselves resources: profiles carry identity, preferences, and
  history, and can grant, lend, and share resources with each other — making
  mutual aid and accountability structural features, not add-ons.

Two frameworks are baked in from the bedrock:

- **Restorative Justice** — when harm occurs (a deleted file, a broken
  configuration, a compromised resource), the system's first response is
  restoration and repair, not punishment or silent failure.
- **Mutual Aid** — resources can flow between users who need them, voluntarily
  and transparently. The OS should make helping each other easy, not just
  possible.

### 5. The metaphor belongs to the user

Windows uses the office metaphor: desktop, files, folders. That metaphor suits
knowledge workers. It does not suit everyone. A plumber thinks in flows, a
musician in tracks and layers, a farmer in seasons and yields. Trellis OS
should let users (or communities of users) adopt metaphors that match how they
actually think — the UI is a lens, not a mandate.

## What This Means in Practice

- No planned obsolescence. Hardware support is a priority, not a cost center.
- Old hardware is a first-class target, not a compatibility afterthought.
- Hardware support is organized as a **driver/resource catalog**: drivers are
  services that identify hardware and expose it as resources, carrying trust
  metadata and revival notes. Supporting obscure or ancient hardware is a
  celebrated contribution, not a burden.
- The system should degrade gracefully: when a resource is untrustworthy or
  absent, the OS should say so plainly and keep working with what it has.
- Complexity should serve the user, not the vendor.

## Open Questions

This document captures the vision. Details still being developed:

- How "trust" is represented and enforced at the resource level.
- How user-selectable metaphors map onto a common resource model.
- How restorative justice applies to irreversible operations (deletion).
- How mutual aid is expressed technically (resource lending? federated pools?).
- Target hardware tiers and the path from microcontroller to GUI.
