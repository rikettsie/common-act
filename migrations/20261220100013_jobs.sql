create table jobs (
    id            bigint generated always as identity primary key,
    kind          text not null,
    payload       jsonb not null,
    status        job_status not null default 'pending',
    attempts      integer not null default 0,
    max_attempts  integer not null default 8,
    run_at        timestamptz not null default now(),
    locked_at     timestamptz,
    locked_by     text,
    last_error    text,
    dedup_key     text unique,
    created_at    timestamptz not null default now(),
    finished_at   timestamptz,

    constraint jobs_kind_format check (kind ~ '^[a-z][a-z0-9_.]{0,63}$'),
    constraint jobs_attempts check (attempts >= 0 and max_attempts >= 1 and attempts <= max_attempts),
    constraint jobs_lock_consistency check ((status = 'running') = (locked_at is not null)),
    constraint jobs_finished_consistency check ((status in ('done', 'dead')) = (finished_at is not null))
);
create index jobs_ready on jobs (run_at) where status = 'pending';
