# Auth

obtain a key by registering on https://opendata.nationalrail.co.uk/

Your password is on the "My feeds" page

## Realtime trip instances and cache migration

The GTFS-RT trip descriptor continues to use the canonical static `trip_id`.
Entity IDs and internal platform/RID caches use `trip_id@YYYYMMDD` so
identical schedules on different operating dates remain independent.
The feed publishes timed updates and explicit full cancellations, not empty
or platform-only records or positionless train-order consist records.
Platform and formation metadata remain available through the existing JSON
endpoints. Calls without a service-date parameter prefer
the current UK service date, falling back to an active overnight instance.
Call either endpoint with `?start_date=YYYYMMDD` for exact-date metadata.

The first startup with the dated cache format intentionally discards legacy
undated-key forecast records and does not reuse `platforms_v2.bin`; those
records may contain mixed operating dates. Existing formation snapshots are
unchanged. New persistence files are `platforms_by_instance.bin` and
`rid_by_instance.bin`. Fresh Darwin messages repopulate the caches.

Only yesterday, today and tomorrow in Europe/London are retained; completed
timed trips expire after one hour, and obsolete trip IDs/dates are removed
after static GTFS refresh. No cached trip updates are published until static
GTFS is available for validation.
