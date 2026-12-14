-- The role the application connects with. It is created without a password:
-- the deployment environment sets one (alter role ... password ...).
-- Roles are cluster-wide, so creation is idempotent across databases.
do $$
begin
    if not exists (select 1 from pg_roles where rolname = 'common_act_app') then
        create role common_act_app login;
    end if;
end;
$$;

grant usage on schema public to common_act_app;
grant select, insert, update, delete on all tables in schema public to common_act_app;
grant usage, select on all sequences in schema public to common_act_app;

-- History is append-only: the application may read and add, never change or remove.
revoke update, delete, truncate on subject_events, community_events from common_act_app;

-- Migration bookkeeping belongs to the migrating role only.
revoke all on _sqlx_migrations from common_act_app;

-- Tables and sequences created by later migrations get the same rights;
-- a migration adding a history table must revoke update/delete explicitly.
alter default privileges in schema public
    grant select, insert, update, delete on tables to common_act_app;
alter default privileges in schema public
    grant usage, select on sequences to common_act_app;
