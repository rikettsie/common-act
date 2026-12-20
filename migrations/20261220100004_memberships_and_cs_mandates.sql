create table memberships (
    id                   uuid primary key default uuidv7(),
    community_id         uuid not null references communities (id),
    user_id              uuid not null references users (id),
    role                 membership_role not null,
    owner_membership_id  uuid,              -- renseigné seulement pour un co-membre
    status               membership_status not null default 'invited',
    invited_at           timestamptz not null default now(),
    invited_by           uuid references users (id),
    invitation_reminded_at timestamptz,
    joined_at            timestamptz,
    removed_at           timestamptz,
    do_not_contact       boolean not null default false,
    digest_enabled       boolean not null default true,
    digest_sent_up_to    timestamptz,

    unique (community_id, user_id),
    unique (id, community_id),

    -- Un co-membre est rattaché à un propriétaire de la même copropriété ; les autres non.
    constraint memberships_co_member_has_owner
        check ((role = 'co_member') = (owner_membership_id is not null)),
    constraint memberships_owner_same_community
        foreign key (owner_membership_id, community_id)
        references memberships (id, community_id),
    constraint memberships_not_own_owner check (owner_membership_id <> id),

    constraint memberships_active_has_joined
        check (status <> 'active' or joined_at is not null),
    constraint memberships_removed_has_date
        check ((status = 'removed') = (removed_at is not null)),
    -- « Ne plus me contacter » n'a de sens qu'après un refus.
    constraint memberships_do_not_contact_only_declined
        check (not do_not_contact or status = 'declined'),
    -- Le Syndic ne reçoit pas le digest des commentaires.
    constraint memberships_syndic_no_digest
        check (role <> 'syndic' or not digest_enabled)
);

-- Au plus un co-membre (invité ou actif) par propriétaire.
create unique index memberships_one_co_member_per_owner
    on memberships (owner_membership_id)
    where role = 'co_member' and status in ('invited', 'active');

create table cs_mandates (
    id             uuid primary key default uuidv7(),
    community_id   uuid not null,
    membership_id  uuid not null,
    ag_date        date not null,       -- date de l'AG qui a désigné ce membre
    ended_on       date,
    created_by     uuid not null references users (id),

    foreign key (membership_id, community_id) references memberships (id, community_id),
    constraint cs_mandates_dates check (ended_on is null or ended_on >= ag_date)
);

-- Un seul mandat en cours par personne.
create unique index cs_mandates_one_active
    on cs_mandates (membership_id) where ended_on is null;
