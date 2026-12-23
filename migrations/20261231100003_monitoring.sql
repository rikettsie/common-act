-- Monitoring (0039): when the sweeper and the backup last ran, and the
-- alerts sent to the operator, at most one an hour.

create table ops_heartbeats (
    name     text primary key,
    beat_at  timestamptz not null,
    constraint ops_heartbeats_name check (name in ('sweep', 'backup'))
);

create table operator_alerts (
    id       bigint generated always as identity primary key,
    sent_at  timestamptz not null,
    -- What the alert said: job kinds and counts, never personal data.
    summary  text not null
);
create index operator_alerts_sent on operator_alerts (sent_at);
