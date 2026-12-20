create table tokens (
    token_hash     bytea primary key,
    purpose        token_purpose not null,
    user_id        uuid not null references users (id),
    community_id   uuid not null references communities (id),
    membership_id  uuid,
    poll_id        uuid,
    handoff_id     uuid,
    created_at     timestamptz not null default now(),
    expires_at     timestamptz not null,
    used_at        timestamptz,
    revoked_at     timestamptz,

    foreign key (membership_id, community_id) references memberships (id, community_id),
    foreign key (poll_id, community_id) references polls (id, community_id),
    foreign key (handoff_id, community_id) references syndic_handoffs (id, community_id),

    constraint tokens_hash_length check (octet_length(token_hash) = 32),
    constraint tokens_expiry check (expires_at > created_at),
    constraint tokens_used_or_revoked check (used_at is null or revoked_at is null),
    -- Chaque usage a exactement les références dont il a besoin.
    constraint tokens_purpose_references check (
        (purpose = 'login'         and membership_id is null     and poll_id is null     and handoff_id is null)
        or (purpose = 'invitation' and membership_id is not null and poll_id is null     and handoff_id is null)
        or (purpose = 'vote'       and membership_id is not null and poll_id is not null and handoff_id is null)
        or (purpose = 'syndic_action' and membership_id is not null and poll_id is null and handoff_id is not null)
    ),
    -- Lien de connexion : 15 minutes au plus.
    constraint tokens_login_lifetime check (
        purpose <> 'login' or expires_at <= created_at + interval '15 minutes'
    )
);

-- Vote par e-mail : un seul lien utilisé par personne et par scrutin (« usage unique et définitif »).
create unique index tokens_one_email_vote_per_person
    on tokens (poll_id, membership_id) where purpose = 'vote' and used_at is not null;
-- Au plus un lien de vote valide par personne et par scrutin.
create unique index tokens_one_live_vote_link
    on tokens (poll_id, membership_id)
    where purpose = 'vote' and used_at is null and revoked_at is null;

create table sessions (
    id_hash       bytea primary key,
    user_id       uuid not null references users (id),
    community_id  uuid not null references communities (id),
    created_at    timestamptz not null default now(),
    last_seen_at  timestamptz not null default now(),
    revoked_at    timestamptz,

    constraint sessions_hash_length check (octet_length(id_hash) = 32),
    constraint sessions_seen_after_creation check (last_seen_at >= created_at)
);
create index sessions_by_user on sessions (user_id) where revoked_at is null;
