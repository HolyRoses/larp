# Offline Store

The local Store displays a catalogue, product details and an Unlock action.
Purchases are recorded locally and survive restarts. External networking,
Xbox sign-in, checkout, payments and content downloads are disabled.

## Launch and ownership

Set `LARP_OFFLINE_STORE=1` before starting larp. Packaged launchers use
`store-series-s.cmd` or `store-series-x.cmd`, which pass `-OfflineStore` to
`bin/launch.ps1`. Activation happens after the launcher's environment cleanup.
To prepare an unpacked stock Windows runtime, run:

```sh
python tools/offline-store/package_runtime.py /path/to/runtime
```

The helper configures the Store switch without supplying owned IDs or changing
the runtime's data/cache paths. Ordinary console launchers leave the Store UI
disabled.

Unlocking is performed through the Store's details/confirmation interface.
Ownership comes only from the purchase ledger; environment variables and saved
menu overrides do not grant products.

The purchase ledger is scoped by title and local user:

```text
<data>/<title-id>/larp-store/<user-id>/purchases.json
```

It sits beside `saves` and `storage`, outside the shader cache. Catalogue cards,
details, owned-product enumeration and durable-licence checks use this shared
ownership state. Associated-product queries list local catalogue products;
entitled-product queries list owned ones. Other Store APIs return their offline
responses.

Unlock persists the record on a worker before showing Unlocked. Writes validate
the schema, title/user identity and product IDs, merge on-disk records under an
exclusive lock, flush a temporary file and replace the JSON atomically. A failed
write does not grant ownership. Records persist independently of catalogue
membership. The reader accepts compatible record-source tags in existing files;
new records always use `local_purchase`.

Ownership is loaded once per process. Close the game before replacing or removing
the ledger. With no ledger records, durable licences are unowned. Removing local
ownership does not edit the game's saves; appearance or inventory state already
recorded by the game may persist.

Unlock records are self-declared local state. They do not verify Xbox account
purchases or import signed Xbox licences. Product metadata is locally supplied; it does not represent
an official Store service response, payment or installation.

## Catalogue and presentation

- `crates/larp-hle/src/modules/offline_store.xml` supplies the native commerce
  template, including the `offline_addons` category. Rust fills its named Store
  ID tokens once and retains the rendered XML for the native parser.
- `crates/larp-hle/src/modules/offline_store.rs` supplies product metadata,
  SDK-shaped query records, catalogue presentation, details and purchase actions.
- `apps/larp/src/offline_store.rs` integrates native Store entry, XML loading,
  the content model, selection actions and screen lifecycle.
- `crates/larp-gpu/src/overlay/store.rs` draws the catalogue decoration and
  product details.
- `tools/offline-store/package_runtime.py` prepares the Store launchers while
  preserving the runtime's settings and data/cache paths.

### Example catalogue data

Example catalogue information is sourced from these product-page references:

- [Ultimate Edition Upgrade](https://www.xbox.com/en-US/games/store/grand-theft-auto-vi-ultimate-edition-upgrade/9PN4LLBR8RCH)
- [Vintage Vice City Pack](https://www.xbox.com/en-US/games/store/grand-theft-auto-vi-vintage-vice-city-pack/9PLVSSH8849X)

These pages are documentation references; the code does not contact them at
runtime. The bundled catalogue uses placeholder product IDs `AAAAAAAAAAAA` and
`BBBBBBBBBBBB`, defined once as `ULTIMATE_STORE_ID` and `VINTAGE_STORE_ID` in the
HLE module. The XML uses `{{ULTIMATE_STORE_ID}}` and `{{VINTAGE_STORE_ID}}` tokens;
`xml()` substitutes the Rust constants once, so SDK query records and native
commerce data share the same IDs. IDs must be distinct, 12-character ASCII
alphanumeric values. Invalid IDs and missing, repeated or unresolved tokens are
rejected. The XML is embedded at compile time, not loaded from a Windows file.

The supplied catalogue does not unlock real game assets. Unlocking an example
item records local ownership of its placeholder ID; it does not grant a real
Xbox product licence or download, install or modify game assets. Product names
and descriptions illustrate the local Store interface.

The catalogue contains two product cards. Each product has a platform Store ID,
a logical product ID and an action URI. A structural section/header record groups
the cards and is not actionable.

The native catalogue handles card geometry, hit targets and navigation. A sunset
hero follows selection. X/View opens details; A/Enter confirms and B/Escape backs
out. Native catalogue notifications do not open details. Details can be closed
and reopened without leaving Store.

Native callbacks publish visibility and selection. Painting happens outside the
title UI lock, using owned display strings. Back and teardown hide the hero;
unrelated reference releases cannot hide an active Store screen. Details and
settings have overlay/input priority. Catalogue decoration requires alpha
blending; unsupported outputs use the native page without decoration.

## Native integration

The integration supports executable SHA-256
`b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93`.
Every native entry and displaced call/branch is verified before any hook is
installed. Store activation on an unsupported image fails startup explicitly.
The feature is opt-in because its native bindings cover this executable image.

Store entry uses availability category 3 in the game's script/UI. Local
availability applies only at the supported Store script sites in program
`0x17ca1d94`, with checked argument counts, mode, request and receiver.
Unrelated availability checks and network connectivity hints use their native
results. Networking, authentication and security calls remain offline.

Two Store creation/refresh call sites use a scoped user-readiness result. The
shared readiness function handles all other callers. This permits local Store
initialization without granting general online availability.

The native XML parser owns its allocations and runs its end-of-input validator.
Acceptance requires complete consumption, a closed document, expected parser
state and all expected category/product identifiers. Completion flags represent
success or failure. Invalid input releases partial records through verified
native destructors, resets the owner and stops repeated incompatible allocations.

The first-page query publishes its pending state before invoking the SDK, so
inline completion can consume the query and publish its result. Success keeps
the completion state; SDK failure sets the native failure result. Both inline
and queued completion paths have regression coverage.

The content model consists of a section/header and separately bound product rows,
with native property identifiers, action data and column values. The native
converter consumes borrowed records synchronously and owns its allocations and
GC barriers. Header validation and complete XML/SDK state guard local content and
post-load readiness. Conversion failure disables local content.

At Store loading site `0x1a0514`, the optional empty service-list operation
reports native completion status 3 when local content is ready. Its list stays
null: catalogue rows come from the local content provider. The completion is
scoped to this Store request, with native timeout settings and unrelated callers
using their standard behavior.

## Logging and validation

Normal Store output covers startup readiness, ownership loading, completed
purchases and actionable failures.

Regression coverage includes activation parsing, XML/category membership, native
script guards, partial cleanup, inline query ordering, loading completion, content
conversion, View/notification separation, overlay lifecycle, purchase failures,
atomic ownership persistence and restart loading. Packaging checks cover Store
switches, post-cleanup activation, both consoles and preservation of settings.
