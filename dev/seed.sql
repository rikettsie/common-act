-- Fictional development data: « Résidence Démo » (subdomain `demo`).
-- Every name and address here is invented. Running it twice does nothing.

do $$
declare
    admin_user uuid;
    community uuid;
    general_key uuid;
    owners uuid[] := '{}';
    member uuid;
    lot uuid;
    syndic_member uuid;
    partner uuid;
    subject_pending uuid;
    subject_open uuid;
    subject_handed uuid;
    subject_rejected uuid;
    subject_abandoned uuid;
    subject_private uuid;
    poll_open uuid;
    poll_handed uuid;
    poll_rejected uuid;
    motion uuid;
    tag_ag uuid;
    tag_travaux uuid;
    first_names text[] := array['Alice', 'Bruno', 'Chloé', 'David', 'Élodie', 'François', 'Gaëlle',
        'Hugo', 'Inès', 'Julien', 'Karima', 'Louis', 'Manon', 'Nicolas', 'Océane', 'Pierre',
        'Quentin', 'Rose', 'Samuel', 'Théa'];
    i int;
begin
    if exists (select 1 from communities where subdomain = 'demo') then
        raise notice 'seed: community "demo" already exists, nothing to do';
        return;
    end if;

    insert into users (email, first_name, last_name)
    values ('admin@example.test', 'Admin', 'Plateforme') returning id into admin_user;
    insert into platform_admins (user_id) values (admin_user);

    insert into communities (name, subdomain, address, welcome_text, syndic_name, created_by)
    values ('Résidence Démo', 'demo', '1 rue de l''Exemple, 75000 Paris',
            'Bienvenue sur l''espace des copropriétaires de la Résidence Démo.',
            'Cabinet Exemple Gestion', admin_user)
    returning id into community;

    insert into tantieme_keys (community_id, code, label)
    values (community, 'general', 'Tantièmes généraux') returning id into general_key;

    -- 20 owners, one flat each, 35 to 65 general tantièmes.
    for i in 1..20 loop
        insert into users (email, first_name, last_name)
        values (format('owner%s@example.test', i), first_names[i], format('Démo%s', i))
        returning id into member;
        insert into memberships (community_id, user_id, role, status, invited_by, joined_at)
        values (community, member, 'owner', 'active', admin_user, now() - interval '30 days')
        returning id into member;
        owners := owners || member;

        insert into lots (community_id, number, description)
        values (community, i::text, format('Appartement %s', i)) returning id into lot;
        insert into lot_tantiemes (lot_id, key_id, community_id, amount)
        values (lot, general_key, community, 35 + (i * 7) % 31);
        insert into lot_ownerships (community_id, lot_id, owner_membership_id, valid_during)
        values (community, lot, member, tstzrange(now() - interval '3 years', null));
    end loop;

    -- A co-member for owner 1, and a Syndic contact.
    insert into users (email, first_name, last_name)
    values ('partner1@example.test', 'Yann', 'Démo1') returning id into partner;
    insert into memberships (community_id, user_id, role, owner_membership_id, status, joined_at)
    values (community, partner, 'co_member', owners[1], 'active', now() - interval '20 days');

    insert into users (email, first_name, last_name)
    values ('syndic@example.test', 'Sophie', 'Gestionnaire') returning id into member;
    insert into memberships (community_id, user_id, role, status, joined_at, digest_enabled)
    values (community, member, 'syndic', 'active', now() - interval '30 days', false)
    returning id into syndic_member;

    -- CS: owners 1 to 5, designated at the last general assembly.
    for i in 1..5 loop
        insert into cs_mandates (community_id, membership_id, ag_date, created_by)
        values (community, owners[i], current_date - 90, admin_user);
    end loop;

    insert into tags (community_id, name) values (community, 'AG') returning id into tag_ag;
    insert into tags (community_id, name) values (community, 'Travaux') returning id into tag_travaux;

    -- 1. Pending: waiting for a CS member to validate it.
    insert into subjects (community_id, author_membership_id, title, description, visibility)
    values (community, owners[7], 'Vélos dans le hall',
            'Des vélos encombrent le hall d''entrée. Peut-on installer un local à vélos ?', 'public')
    returning id into subject_pending;

    -- 2. Open, with a poll in progress.
    insert into subjects (community_id, author_membership_id, title, description, visibility)
    values (community, owners[8], 'Ampoules grillées dans l''escalier B',
            'Trois ampoules ne fonctionnent plus entre le 2e et le 4e étage.', 'public')
    returning id into subject_open;
    update subjects set status = 'open', opened_at = now() - interval '3 days',
        opened_by_membership_id = owners[1]
    where id = subject_open;
    insert into polls (community_id, subject_id, question, deadline, created_by, opened_at)
    values (community, subject_open,
            'Demander au Syndic de faire remplacer les ampoules de l''escalier B ?',
            now() + interval '4 days', owners[8], now() - interval '2 days')
    returning id into poll_open;
    insert into poll_electors (poll_id, owner_membership_id, community_id, weight)
    select poll_open, ownership.owner_membership_id, community, sum(lt.amount)
    from lot_ownerships ownership
    join lot_tantiemes lt on lt.lot_id = ownership.lot_id and lt.key_id = general_key
    where ownership.community_id = community and ownership.valid_during @> now()
    group by ownership.owner_membership_id;
    for i in 1..6 loop
        insert into poll_votes (poll_id, owner_membership_id, community_id, choice, channel,
                                cast_by_membership_id)
        values (poll_open, owners[i], community,
                case when i = 6 then 'abstain' else 'yes' end::vote_choice,
                case when i % 2 = 0 then 'email' else 'app' end::vote_channel, owners[i]);
    end loop;
    insert into subject_tags (subject_id, tag_id, community_id) values (subject_open, tag_travaux, community);

    -- 3. Adopted, certified and handed to the Syndic.
    insert into subjects (community_id, author_membership_id, title, description, visibility)
    values (community, owners[2], 'Renouvellement des clés de la porte principale',
            'Plusieurs clés ont été perdues ; il faut changer le cylindre et refaire des clés.',
            'public')
    returning id into subject_handed;
    update subjects set status = 'open', opened_at = now() - interval '20 days',
        opened_by_membership_id = owners[1]
    where id = subject_handed;
    insert into polls (community_id, subject_id, question, deadline, created_by, opened_at)
    values (community, subject_handed, 'Changer le cylindre et commander 40 clés ?',
            now() + interval '1 day', owners[2], now() - interval '19 days')
    returning id into poll_handed;
    insert into poll_electors (poll_id, owner_membership_id, community_id, weight)
    select poll_handed, owner_membership_id, community, weight
    from poll_electors where poll_id = poll_open;
    for i in 1..12 loop
        insert into poll_votes (poll_id, owner_membership_id, community_id, choice, channel,
                                cast_by_membership_id)
        values (poll_handed, owners[i], community,
                case when i <= 10 then 'yes' else 'no' end::vote_choice, 'app', owners[i]);
    end loop;
    update polls p set status = 'closed', closed_at = now() - interval '10 days',
        yes_weight = r.yes, no_weight = r.no, abstain_weight = r.abstain, total_weight = r.total,
        households_voted = r.voted, households_total = r.households,
        outcome = case when r.yes > r.no then 'adopted'
                       when r.yes + r.no = 0 then 'rejected_no_votes'
                       else 'rejected' end::poll_outcome
    from (
        select
            coalesce(sum(e.weight) filter (where v.choice = 'yes'), 0) as yes,
            coalesce(sum(e.weight) filter (where v.choice = 'no'), 0) as no,
            coalesce(sum(e.weight) filter (where v.choice = 'abstain'), 0) as abstain,
            sum(e.weight) as total,
            count(v.owner_membership_id)::int as voted,
            count(*)::int as households
        from poll_electors e
        left join poll_votes v
            on v.poll_id = e.poll_id and v.owner_membership_id = e.owner_membership_id
        where e.poll_id = poll_handed
    ) r
    where p.id = poll_handed;
    insert into cs_motions (community_id, subject_id, poll_id, kind, cs_size, majority_required,
                            deadline, created_at)
    values (community, subject_handed, poll_handed, 'poll_certification', 5, 3,
            now() - interval '3 days', now() - interval '10 days')
    returning id into motion;
    for i in 1..3 loop
        insert into cs_motion_votes (motion_id, membership_id, community_id, approve)
        values (motion, owners[i], community, true);
    end loop;
    update cs_motions set status = 'approved', resolved_at = now() - interval '9 days'
    where id = motion;
    update polls set status = 'certified', certified_at = now() - interval '9 days'
    where id = poll_handed;
    update subjects set status = 'decided', decision_outcome = 'adopted',
        closed_at = now() - interval '9 days'
    where id = subject_handed;
    update subjects set status = 'handed_to_syndic', syndic_visible_at = now() - interval '8 days'
    where id = subject_handed;
    insert into syndic_handoffs (community_id, subject_id, request_text, handed_by_membership_id,
                                 handed_at)
    values (community, subject_handed,
            'Faire changer le cylindre de la porte principale et commander 40 clés.',
            owners[1], now() - interval '8 days');
    insert into subject_tags (subject_id, tag_id, community_id) values (subject_handed, tag_travaux, community);

    -- 4. Rejected by the poll.
    insert into subjects (community_id, author_membership_id, title, description, visibility)
    values (community, owners[9], 'Repeindre le hall en vert',
            'Proposition de changer la couleur du hall.', 'public')
    returning id into subject_rejected;
    update subjects set status = 'open', opened_at = now() - interval '40 days',
        opened_by_membership_id = owners[2]
    where id = subject_rejected;
    insert into polls (community_id, subject_id, question, deadline, created_by, opened_at)
    values (community, subject_rejected, 'Repeindre le hall en vert ?',
            now() + interval '1 day', owners[9], now() - interval '39 days')
    returning id into poll_rejected;
    insert into poll_electors (poll_id, owner_membership_id, community_id, weight)
    select poll_rejected, owner_membership_id, community, weight
    from poll_electors where poll_id = poll_open;
    for i in 1..10 loop
        insert into poll_votes (poll_id, owner_membership_id, community_id, choice, channel,
                                cast_by_membership_id)
        values (poll_rejected, owners[i], community,
                case when i <= 3 then 'yes' else 'no' end::vote_choice, 'app', owners[i]);
    end loop;
    update polls p set status = 'closed', closed_at = now() - interval '30 days',
        yes_weight = r.yes, no_weight = r.no, abstain_weight = r.abstain, total_weight = r.total,
        households_voted = r.voted, households_total = r.households, outcome = 'rejected'
    from (
        select
            coalesce(sum(e.weight) filter (where v.choice = 'yes'), 0) as yes,
            coalesce(sum(e.weight) filter (where v.choice = 'no'), 0) as no,
            coalesce(sum(e.weight) filter (where v.choice = 'abstain'), 0) as abstain,
            sum(e.weight) as total,
            count(v.owner_membership_id)::int as voted,
            count(*)::int as households
        from poll_electors e
        left join poll_votes v
            on v.poll_id = e.poll_id and v.owner_membership_id = e.owner_membership_id
        where e.poll_id = poll_rejected
    ) r
    where p.id = poll_rejected;
    insert into cs_motions (community_id, subject_id, poll_id, kind, cs_size, majority_required,
                            deadline, created_at)
    values (community, subject_rejected, poll_rejected, 'poll_certification', 5, 3,
            now() - interval '23 days', now() - interval '30 days')
    returning id into motion;
    for i in 1..3 loop
        insert into cs_motion_votes (motion_id, membership_id, community_id, approve)
        values (motion, owners[i], community, true);
    end loop;
    update cs_motions set status = 'approved', resolved_at = now() - interval '29 days'
    where id = motion;
    update polls set status = 'certified', certified_at = now() - interval '29 days'
    where id = poll_rejected;
    update subjects set status = 'decided', decision_outcome = 'rejected',
        closed_at = now() - interval '29 days'
    where id = subject_rejected;

    -- 5. Abandoned (refused while pending), with its reason.
    insert into subjects (community_id, author_membership_id, title, description, visibility)
    values (community, owners[11], 'Ampoules escalier B',
            'Les ampoules de l''escalier B sont grillées.', 'public')
    returning id into subject_abandoned;
    update subjects set status = 'abandoned', closed_at = now() - interval '2 days',
        abandon_reason = 'Doublon du sujet « Ampoules grillées dans l''escalier B ».'
    where id = subject_abandoned;

    -- 6. Private discussion between two owners and the CS.
    insert into subjects (community_id, author_membership_id, title, description, visibility)
    values (community, owners[12], 'Bruit tardif au 3e étage',
            'Échange privé pour trouver une solution à l''amiable.', 'private')
    returning id into subject_private;
    update subjects set status = 'open', opened_at = now() - interval '5 days',
        opened_by_membership_id = owners[3]
    where id = subject_private;
    insert into subject_participants (subject_id, membership_id, community_id, added_by)
    values (subject_private, owners[13], community, owners[12]);

    insert into comments (community_id, subject_id, author_membership_id, body)
    values (community, subject_open, owners[9], 'L''ampoule du 3e clignote aussi.'),
           (community, subject_open, owners[8], 'Merci, je l''ajoute à la liste.'),
           (community, subject_private, owners[13], 'Je propose qu''on en parle ce week-end.');

    insert into subject_events (community_id, subject_id, actor_kind, actor_membership_id, kind)
    select community, s.id, 'member', s.author_membership_id, 'created'
    from subjects s where s.community_id = community;

    insert into community_events (community_id, actor_kind, actor_user_id, kind)
    values (community, 'platform_admin', admin_user, 'created');

    raise notice 'seed: created « Résidence Démo » (demo) with % owners', array_length(owners, 1);
end;
$$;
