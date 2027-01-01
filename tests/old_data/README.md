# What older releases left on a user's disk

`TAG.tar.gz` holds the data, state and configuration folders a user of release `TAG` had: files on drive C with their attributes, profiles, desktop objects, a package they trust with its grant, learned words and settings.
`tools/old_data.sh TAG` made it once with that release; it is never made again, because a later build would no longer make old data.
`tests/integration/old_data.rs` and two tests of `own_builds.rs` open it with today's Warpine (ADR-0252).
