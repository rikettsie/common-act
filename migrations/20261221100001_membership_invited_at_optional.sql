-- `invited_at` stays empty while an owner is only listed: it is set when the
-- invitation is actually sent (0014). The default still covers the
-- `invited` default status.
alter table memberships
    alter column invited_at drop not null;

alter table memberships
    add constraint memberships_listed_not_invited
        check (status <> 'listed' or invited_at is null),
    add constraint memberships_invited_has_date
        check (status <> 'invited' or invited_at is not null);
