use super::genres::{neighbours, FAMILIES, GENRES};
use super::*;

fn compiles(song: &Song) {
    let compiled = crate::driver::compile_with(&song.source, None, false, Some("composed.slt".into()), false);
    assert!(compiled.ok(), "{}: {:?}\n{}", song.style, compiled.errors, song.source);
    let top: Vec<&str> = compiled.song.section_order.iter().map(|s| s.as_str()).filter(|s| !s.contains('~')).collect();
    assert_eq!(top, ["focus", "work", "tension", "done"], "{}", song.source);
}

fn sections_are_whole_loops(song: &Song) {
    // Every section a whole loop of 8 bars, the stinger 2, with layers to bring in.
    let music = crate::game::GameMusic::new(48_000);
    let info = music.load_song_with("s", &song.source, None, false).unwrap();
    let bars: Vec<usize> = info.sections.iter().map(|s| s.bars).collect();
    assert_eq!(bars, [8, 8, 8, 2], "{}", song.source);
    assert!(info.sections[0].layers.len() >= 2 && info.sections[1].layers.len() >= 3, "{}", song.source);
}

#[test]
fn hundreds_of_songs_in_every_family_compile_and_differ() {
    for (fi, family) in FAMILIES.iter().enumerate() {
        let genres: Vec<_> = GENRES.iter().filter(|g| g.family == family.name).collect();
        let per_family = 96u64;
        let mut fingerprints = std::collections::HashSet::new();
        let mut keys = std::collections::HashSet::new();
        for n in 0..per_family {
            let g = genres[n as usize % genres.len()];
            let brief = Brief { style: Some(g.name.to_string()), ..Brief::default() };
            let song = compose(&brief, n * 7919 + fi as u64 * 104_729 + 1);
            assert_eq!(song.genres, [g.name, g.name, g.name], "{}", g.name);
            assert_eq!(song.family, family.name);
            compiles(&song);
            if n % 24 == 0 {
                sections_are_whole_loops(&song);
            }
            keys.insert(song.instruments[0].clone());
            fingerprints.insert(song.fingerprint);
        }
        // Beyond the tunes (new in every song), nearly all differ in key, tempo, harmony,
        // instruments or rhythm.
        assert!(
            fingerprints.len() as u64 * 10 >= per_family * 9,
            "{}: only {} distinct songs of {}",
            family.name,
            fingerprints.len(),
            per_family
        );
        assert!(keys.len() >= 2, "{} always plays {:?}", family.name, keys);
    }
}

#[test]
fn every_genre_writes_songs_that_compile_and_differ() {
    for (i, g) in GENRES.iter().enumerate() {
        let mut fingerprints = std::collections::HashSet::new();
        for n in 0..6u64 {
            let song = compose(&Brief { style: Some(g.name.into()), ..Brief::default() }, n * 31 + i as u64 * 1009 + 5);
            compiles(&song);
            let tempo: u32 = song.source.lines().find_map(|l| l.strip_prefix("bpm ")).unwrap().parse().unwrap();
            let range = g.tempo.unwrap_or(genres::family(g.family).tempo);
            assert!(tempo >= range.0 && tempo <= range.1, "{} at {} bpm", g.name, tempo);
            fingerprints.insert(song.fingerprint);
        }
        assert!(fingerprints.len() >= 5, "{}: {} distinct of 6", g.name, fingerprints.len());
    }
}

#[test]
fn genres_sound_their_own_way() {
    // Genres in one family differ in what plays: not only the tempo.
    let song = |name: &str| compose(&Brief { style: Some(name.into()), energy: Some(0.6), ..Brief::default() }, 11);
    let trap = song("trap");
    assert!(trap.source.contains("patch boom808") && trap.source.contains("TR-808"), "{}", trap.source);
    let bossa = song("bossa nova");
    assert!(bossa.source.contains("instrument guitar") && bossa.source.contains("rim"), "{}", bossa.source);
    let blues = song("blues");
    assert!(blues.source.contains("\"x.xx.xx.xx.x"), "a shuffle: {}", blues.source);
    let ambient = song("ambient");
    assert!(!ambient.source.contains("drumkit") && !ambient.source.contains("kick"), "{}", ambient.source);
    let doom = song("doom metal");
    let thrash = song("thrash metal");
    let bpm = |s: &Song| s.source.lines().find_map(|l| l.strip_prefix("bpm ")).unwrap().parse::<u32>().unwrap();
    assert!(bpm(&doom) < 90 && bpm(&thrash) > 160);
    let flamenco = song("flamenco");
    assert!(flamenco.source.contains("clap"), "{}", flamenco.source);
    let amapiano = song("amapiano");
    assert!(amapiano.source.contains("patch logdrum"), "{}", amapiano.source);
    let reggae = song("reggae");
    assert!(reggae.source.contains("kick layer 1") || reggae.source.contains("rim layer 1"), "{}", reggae.source);
}

#[test]
fn a_mix_plays_each_genre_in_its_mood() {
    for seed in 0..12u64 {
        let song = compose(&Brief { style: Some("bossa nova verses with a rock chorus".into()), ..Brief::default() }, seed);
        compiles(&song);
        assert_eq!(song.genres, ["bossa nova", "classic rock", "classic rock"]);
        assert_eq!(song.style, "bossa nova verses with a classic rock chorus");
        let focus = song.source.split("section work").next().unwrap();
        let work = song.source.split("section work").nth(1).unwrap().split("section tension").next().unwrap();
        assert!(focus.contains("  guitar ") && !focus.contains("kick"), "{}", song.source);
        assert!(["dgtr ", "rockgtr ", "overdrive "].iter().any(|g| work.contains(g)), "{}", song.source);
        if seed % 4 == 0 {
            sections_are_whole_loops(&song);
        }
    }
    for words in [
        "jazz with a death metal bridge",
        "salsa verses, a k-pop chorus and a dubstep breakdown",
        "ambient and trap",
        "folk, techno, opera",
    ] {
        for seed in 0..6u64 {
            let song = compose(&Brief { style: Some(words.into()), ..Brief::default() }, seed);
            compiles(&song);
            assert!(song.genres[0] != song.genres[2], "{}: {:?}", words, song.genres);
        }
    }
}

#[test]
fn a_next_song_is_a_different_kind_of_song() {
    for seed in 1..60u64 {
        let last = compose(&Brief { style: Some("jazz".into()), ..Brief::default() }, seed);
        let other = compose(&contrast(&last, false, seed), seed + 1000);
        assert_ne!(other.family, last.family);
        assert!((other.energy - last.energy).abs() > 0.1 || (other.brightness - last.brightness).abs() > 0.1);
        let same = compose(&contrast(&last, true, seed), seed + 2000);
        assert_eq!(same.style, "cool jazz");
        assert_ne!(same.instruments[0], last.instruments[0], "the keys should change");
    }
}

#[test]
fn variations_drift_slowly_between_neighbouring_genres() {
    let mut brief = Brief { style: Some("bossa nova".into()), ..Brief::default() };
    let mut song = compose(&brief, 1);
    let mut visited = vec![song.genres[0].clone()];
    for i in 0..60u64 {
        let next = drift(&brief, &song, i + 7);
        let new = compose(&next, i + 100);
        if new.genres[0] == song.genres[0] {
            // A little more or less energy each time, never a jump (a new genre may keep its
            // energy in a narrower range).
            assert!((new.energy - song.energy).abs() <= 0.13, "{} -> {}", song.energy, new.energy);
        } else {
            let here = genres::genre(&song.genres[0]).unwrap();
            assert!(neighbours(here).iter().any(|g| g.name == new.genres[0]), "{} is not next to {}", new.genres[0], song.genres[0]);
            visited.push(new.genres[0].clone());
        }
        brief = next;
        song = new;
    }
    assert!(visited.len() >= 5, "only {:?} in 60 variations", visited);
    assert!(visited.len() <= 35, "too restless: {:?}", visited);

    // A style the listener chose holds.
    let held = Brief { style: Some("bossa nova".into()), hold: true, ..Brief::default() };
    let mut song = compose(&held, 1);
    for i in 0..40u64 {
        let next = drift(&held, &song, i);
        song = compose(&next, i);
        assert_eq!(song.genres[0], "bossa nova");
    }
}

#[test]
fn a_brief_picks_the_style_key_and_instruments() {
    let brief = Brief::from_json(&serde_json::json!({
        "title": "Night Shift", "style": "lofi and chill", "key": "Eb", "tempo": 78, "lead": "kalimba", "keys": "electric piano", "hold": true
    }));
    assert!(brief.hold);
    let song = compose(&brief, 7);
    assert_eq!(song.style, "lo-fi hip-hop");
    assert_eq!(song.title, "Night Shift");
    assert!(song.source.contains("key Eb "), "{}", song.source);
    assert!(song.source.contains("bpm 78"));
    assert!(song.source.contains("instrument kalimba"));
    assert!(song.source.contains("instrument rhodes"));
    assert!(song.summary.starts_with("E♭"));
    assert_eq!(compose(&Brief { style: Some("start a jazz song".into()), ..Brief::default() }, 1).style, "cool jazz");
    let metal = compose(&Brief { style: Some("death metal".into()), ..Brief::default() }, 3);
    assert!(metal.energy >= 0.85);
}

#[test]
fn the_tables_are_whole() {
    let bar = |cell: &[i8]| cell.iter().map(|x| x.unsigned_abs() as i32).sum::<i32>();
    let names: Vec<&str> = GENRES.iter().map(|g| g.name).collect();
    for f in FAMILIES {
        assert!(GENRES.iter().any(|g| g.family == f.name), "{} has no genres", f.name);
        for c in f.comp_focus.iter().chain(f.comp_work.iter()) {
            assert_eq!(bar(c), 8, "{}: {:?}", f.name, c);
        }
        for b in f.bass_focus.iter().chain(f.bass_work.iter()) {
            assert_eq!(b.iter().map(|(l, _)| *l as i32).sum::<i32>(), 8, "{}: {:?}", f.name, b);
        }
        for inst in f.keys.iter().chain(f.pads).chain(f.leads_focus).chain(f.leads_work).chain(f.basses).chain(f.sting) {
            assert!(known(inst), "{}: {}", f.name, inst);
        }
        assert!(known(f.tension_lead) && known(f.tension_ost));
        for n in f.near {
            assert!(FAMILIES.iter().any(|o| o.name == *n), "{} near {}", f.name, n);
        }
        let grooves = f.grooves.iter().copied().chain([f.focus_groove, f.tension_groove]);
        check_grooves(f.name, grooves);
        for h in f.harmony {
            assert!(h.progs.iter().all(|p| (p.len() == 4 || p.len() == 8) && p.iter().all(|d| *d < 7)), "{}", f.name);
        }
    }
    for g in GENRES {
        assert!(FAMILIES.iter().any(|f| f.name == g.family), "{}: no family {}", g.name, g.family);
        for n in g.near {
            assert!(names.contains(n), "{} near {}: no such genre", g.name, n);
        }
        for list in [g.keys, g.pads, g.leads, g.basses].into_iter().flatten() {
            for inst in list {
                assert!(known(inst), "{}: {}", g.name, inst);
            }
        }
        for c in g.comp_work.into_iter().flatten() {
            assert_eq!(bar(c), 8, "{}: {:?}", g.name, c);
        }
        for b in g.bass_work.into_iter().flatten() {
            assert_eq!(b.iter().map(|(l, _)| *l as i32).sum::<i32>(), 8, "{}: {:?}", g.name, b);
        }
        check_grooves(g.name, g.grooves.into_iter().flatten().copied().chain(g.focus_groove));
        for h in g.harmony.into_iter().flatten() {
            assert!(h.progs.iter().all(|p| (p.len() == 4 || p.len() == 8) && p.iter().all(|d| *d < 7)), "{}", g.name);
        }
        assert!(g.energy.0 <= g.energy.1);
        assert!(!neighbours(g).is_empty(), "{} has no neighbours", g.name);
    }
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "a genre is listed twice");
}

fn check_grooves(who: &str, grooves: impl Iterator<Item = genres::Groove>) {
    for groove in grooves {
        for (d, pattern, fill) in groove {
            assert!(crate::music::drum_name(d).is_some(), "{}: {}", who, d);
            for p in [pattern, fill].into_iter().filter(|p| !p.is_empty()) {
                for bar in p.split('|') {
                    assert!([8, 12, 16].contains(&bar.len()), "{}: {} {:?}", who, d, p);
                    assert!(bar.chars().all(|c| "xXo.".contains(c)), "{}: {:?}", who, p);
                }
                let bars = p.split('|').count();
                assert!(8 % bars == 0, "{}: {:?}", who, p);
                if !fill.is_empty() {
                    assert_eq!(pattern.len(), fill.len(), "{}: {} fill", who, d);
                }
            }
        }
    }
}

#[test]
fn the_music_plugin_offers_every_genre() {
    let plugin = include_str!("../../plugin-music/hooks/register.tsx");
    for g in GENRES {
        assert!(plugin.contains(&format!("'{}'", g.name)), "plugin-music/hooks/register.tsx GENRES lacks '{}'", g.name);
    }
}

/// Writes songs that play every instrument (and every kit) alone at the same volume, for
/// `salt-lang levels` to measure, to set `gain` and `kit_level` from:
/// `SALT_CALIBRATE=dir cargo test --release --lib calibration -- --ignored`.
#[test]
#[ignore]
fn calibration() {
    let Ok(dir) = std::env::var("SALT_CALIBRATE") else { return };
    let mut names: Vec<&str> = Vec::new();
    for f in FAMILIES {
        names.extend(f.keys.iter().chain(f.pads).chain(f.leads_focus).chain(f.leads_work).chain(f.basses).chain(f.sting));
        names.extend([f.tension_lead, f.tension_ost]);
    }
    for g in GENRES {
        for list in [g.keys, g.pads, g.leads, g.basses].into_iter().flatten() {
            names.extend(list.iter());
        }
    }
    names.extend(["strings", "faststrings", "timpani", "pulse"]);
    names.sort();
    names.dedup();
    let low = [
        "fbass",
        "pickbass",
        "slapbass",
        "fretless",
        "upright",
        "synthbass",
        "contrabass",
        "celli",
        "moogbass",
        "subbass",
        "boom808",
        "reese",
        "wobble",
        "logdrum",
        "acid",
        "timpani",
        "pulse",
    ];
    let mut head = String::from("@salt 1\nbpm 100\nkey C major\n");
    let mut body = String::from("section all\n");
    for n in &names {
        if let Some(d) = declaration(n) {
            head.push_str(&format!("instrument {} = {}\n", n, d));
        }
        if let Some(p) = patch_body(n) {
            head.push_str(&format!("patch {}\n{}end_patch\n", n, p));
        }
        let notes = if low.contains(n) {
            "qC2 E2 G2 C3 | hG2 E2 | qD2 F2 A2 D3 | hA2 F2 |"
        } else {
            "qC4 E4 G4 C5 | hG4 E4 | qD4 F4 A4 D5 | hA4 F4 |"
        };
        body.push_str(&format!("  {} volume 1 mf {}\n", n, notes));
    }
    body.push_str("end_section\n");
    std::fs::write(format!("{}/instruments.slt", dir), format!("{}\n{}", head, body)).unwrap();
    for kit in ["Power", "Electronic", "TR-808", "Standard", "Room", "Jazz", "Brush", "Orchestra Kit"] {
        let song = format!(
            "@salt 1\nbpm 100\ndrumkit \"{}#{}\"\ninstrument flute = \"{}#Flute\" or flute\nsection all\n  flute volume 1 mf qC4 E4 G4 C5 | hG4 E4 | qD4 F4 A4 D5 | hA4 F4 |\n  kick \"x.......x.x.....\"\n  snare \"....X.......X...\"\n  hihat \"x.x.x.x.x.x.x.x.\"\nend_section\n",
            MSG, kit, MSG
        );
        std::fs::write(format!("{}/kit-{}.slt", dir, kit.replace(' ', "_")), song).unwrap();
    }
}

#[test]
fn a_change_of_style_morphs_through_songs_on_the_way() {
    let last = compose(&Brief { style: Some("celtic".into()), key: Some("D".into()), energy: Some(0.3), ..Brief::default() }, 5);
    let target = Brief { style: Some("heavy metal".into()), key: Some("E".into()), hold: true, ..Brief::default() };
    let way = transition(&last, &target, 1, 3);
    let styles: Vec<&str> = way.iter().map(|b| b.style.as_deref().unwrap()).collect();
    assert!((3..=4).contains(&way.len()), "{:?}", styles);
    assert_eq!(*styles.last().unwrap(), "heavy metal");
    assert!(styles[..styles.len() - 1].iter().all(|s| *s != "celtic" && *s != "heavy metal"), "{:?}", styles);
    // Tempo and energy move towards the target step by step; the key walks by fifths, D to E.
    let tempos: Vec<u32> = way[..way.len() - 1].iter().map(|b| b.tempo.unwrap()).collect();
    let energies: Vec<f64> = way[..way.len() - 1].iter().map(|b| b.energy.unwrap()).collect();
    assert!(tempos.windows(2).all(|w| w[0] <= w[1]) && tempos[0] >= last.tempo, "{} {:?}", last.tempo, tempos);
    assert!(energies.windows(2).all(|w| w[0] <= w[1] + 1e-9), "{:?}", energies);
    let keys: Vec<&str> = way.iter().map(|b| b.key.as_deref().unwrap()).collect();
    assert!(["D", "A"].contains(&keys[0]) && *keys.last().unwrap() == "E", "{:?}", keys);
    assert!(keys.iter().all(|k| ["D", "A", "E"].contains(k)), "{:?}", keys);
    // The first song keeps the last one's lead and pad; the target's own instruments at the end.
    assert_eq!(way[0].lead.as_deref(), Some(last.lead.as_str()));
    assert_eq!(way[0].pad.as_deref(), Some(last.pad.as_str()));
    assert!(way[way.len() - 2].lead.is_none() && way.iter().all(|b| b.hold));
    // Every song on the way compiles.
    for (i, b) in way.iter().enumerate() {
        let song = compose(b, i as u64);
        compiles(&song);
    }
    // The last song arrives at the energy the way was heading for, in the key it walked to.
    assert!(way.last().unwrap().energy.is_some() && way.last().unwrap().key.as_deref() == Some("E"));
    // Neighbours: one song in the new genre with the last one's pad, not another in the old
    // genre first; the same genre: no way at all; a skip: fewer.
    let house = compose(&Brief { style: Some("house".into()), ..Brief::default() }, 1);
    let near = transition(&house, &Brief { style: Some("deep house".into()), ..Brief::default() }, 0, 3);
    assert_eq!(near.iter().map(|b| b.style.clone().unwrap()).collect::<Vec<_>>(), ["deep house", "deep house"]);
    assert_eq!(near[0].pad.as_deref(), Some(house.pad.as_str()));
    assert!(!is_far(&house, &Brief { style: Some("deep house".into()), ..Brief::default() }, 0));
    assert!(!is_far(&house, &Brief { style: Some("house".into()), ..Brief::default() }, 0));
    assert!(is_far(&last, &target, 1));
    assert!(transition(&house, &Brief { style: Some("house".into()), ..Brief::default() }, 0, 3).is_empty());
    assert!(transition(&last, &target, 1, 2).len() <= 3);
    // A mix: the way leads to the genre of the mood that is playing.
    let mix = Brief { style: Some("bossa nova verses with a death metal chorus".into()), ..Brief::default() };
    let leads_to = |mood: usize, genre: &str| {
        let way = transition(&house, &mix, mood, 3);
        let before = genres::genre(way[way.len() - 2].style.as_deref().unwrap()).unwrap();
        before.name == genre || neighbours(before).iter().any(|n| n.name == genre)
    };
    assert!(leads_to(0, "bossa nova") && leads_to(1, "death metal"));
}

#[test]
fn every_genre_has_a_way_to_every_other() {
    for a in genres::GENRES {
        for b in genres::GENRES {
            if a.name != b.name && !genres::neighbours(a).iter().any(|n| n.name == b.name) {
                assert!(!genres::path(a, b).is_empty(), "no way from {} to {}", a.name, b.name);
            }
        }
    }
}

#[test]
fn a_key_in_words_keeps_its_sharp_or_flat() {
    for (words, pc) in [
        ("F sharp minor", 6),
        ("B flat", 10),
        ("Fs", 6),
        ("F#", 6),
        ("Bb minor", 10),
        ("bb minor", 10),
        ("E blues", 4),
        ("B blues", 11),
        ("F minor", 5),
        ("E♭", 3),
    ] {
        assert_eq!(super::parse_tonic(words), Some(pc), "{}", words);
    }
}

#[test]
fn the_mode_in_the_key_is_kept() {
    for (style, key, mode) in [
        ("lofi", "A minor", "minor"),
        ("lofi", "D minor", "minor"),
        ("cool jazz", "C major", "major"),
        ("bossa nova", "D dorian", "dorian"),
        ("rock", "G mixolydian", "mixolydian"),
        ("lofi", "Am", "minor"),
    ] {
        for seed in 0..6u64 {
            let brief = Brief::from_json(&serde_json::json!({"style": style, "key": key}));
            let song = compose(&brief, seed);
            let tonic = key.split(' ').next().unwrap().trim_end_matches('m');
            assert!(song.source.contains(&format!("\nkey {} {}\n", tonic, mode)), "{} in {}: {}", style, key, song.summary);
            assert!(song.notes.is_empty(), "{:?}", song.notes);
            compiles(&song);
        }
    }
    // With no mode, the genre picks one, as before.
    let song = compose(&Brief { style: Some("lofi".into()), key: Some("Eb".into()), ..Brief::default() }, 1);
    assert!(song.source.contains("\nkey Eb "), "{}", song.summary);
}

#[test]
fn a_key_that_is_not_one_is_refused_and_a_tempo_moved_is_said() {
    for bad in ["H minor", "C sharpish", "minor", "C major7"] {
        let brief = Brief { key: Some(bad.into()), ..Brief::default() };
        let e = brief.check().unwrap_err();
        assert!(e.contains(bad) && e.contains("dorian"), "{}", e);
        // Written anyway (a mood player keeps playing), saying the key was not used.
        assert!(compose(&brief, 1).notes.iter().any(|n| n.contains(bad)));
    }
    for good in ["F sharp minor", "Bb", "Ebm", "e♭ major", "B blues", "c# dorian"] {
        assert!(parse_key(good).is_ok(), "{}", good);
    }
    assert_eq!(parse_key("Ebm"), Ok((3, Some(Mode::Minor))));
    let fast = Brief::from_json(&serde_json::json!({"style": "lofi", "tempo": 5000}));
    let notes = fast.check().unwrap();
    let song = compose(&fast, 1);
    assert_eq!(song.notes, notes);
    assert!(notes.len() == 1 && notes[0].starts_with("5000 bpm") && notes[0].contains(&format!("is {} bpm", song.tempo)), "{:?}", notes);
    let slow = Brief::from_json(&serde_json::json!({"style": "bossa nova", "tempo": -1}));
    assert!(slow.check().unwrap()[0].starts_with("0 bpm"), "{:?}", slow.check());
    let fine = Brief::from_json(&serde_json::json!({"style": "lofi", "tempo": 80}));
    assert!(fine.check().unwrap().is_empty() && compose(&fine, 1).tempo == 80);
}

#[test]
fn variations_keep_the_key_and_tempo_asked_for() {
    let mut brief = Brief::from_json(&serde_json::json!({"style": "bossa nova", "key": "D minor", "tempo": 120}));
    let mut song = compose(&brief, 1);
    for i in 0..30u64 {
        assert_eq!(song.tonic, "D", "variation {}: {}", i, song.summary);
        assert!(song.summary.contains("D minor"), "variation {}: {}", i, song.summary);
        // A neighbouring genre may move the tempo into its own range, and says so.
        assert!(song.tempo == 120 || !song.notes.is_empty(), "variation {}: {} bpm", i, song.tempo);
        brief = drift(&brief, &song, i + 7);
        song = compose(&brief, i + 100);
    }
    // A brief with no key or tempo still lets each song choose.
    let free = Brief { style: Some("bossa nova".into()), ..Brief::default() };
    let first = compose(&free, 1);
    let tonics: std::collections::BTreeSet<String> = (0..20u64).map(|i| compose(&drift(&free, &first, i), i).tonic).collect();
    assert!(tonics.len() > 3, "{:?}", tonics);
}

/// Over every pair of genres, the songs on the way only ask what their genre can play, and the
/// tempo and energy keep going one way: a genre that cannot is left out of the way.
#[test]
fn every_morph_moves_one_way() {
    let (mut total, mut back, mut leaps) = (0, 0, 0);
    for a in genres::GENRES {
        let last = compose(&Brief { style: Some(a.name.into()), energy: Some((a.energy.0 + a.energy.1) / 2.0), ..Brief::default() }, 11);
        for b in genres::GENRES {
            if a.name == b.name {
                continue;
            }
            let way = transition(&last, &Brief { style: Some(b.name.into()), ..Brief::default() }, 0, 3);
            assert!((2..=4).contains(&way.len()), "{} to {}: {}", a.name, b.name, way.len());
            total += 1;
            let mut tempos = vec![last.tempo as i64];
            let mut energies = vec![last.energy];
            for step in &way[..way.len() - 1] {
                let g = genres::genre(step.style.as_deref().unwrap()).unwrap();
                let (tempo, note) = asked_tempo(step.tempo.unwrap(), g);
                assert!(note.is_none(), "{} to {}: {} asked {} bpm", a.name, b.name, g.name, tempo);
                let energy = step.energy.unwrap();
                assert!((g.energy.0..=g.energy.1).contains(&energy), "{} to {}: {} asked energy {}", a.name, b.name, g.name, energy);
                tempos.push(tempo as i64);
                energies.push(energy);
            }
            let rising = tempos.last() >= tempos.first();
            if tempos.windows(2).any(|w| if rising { w[1] + 8 < w[0] } else { w[1] > w[0] + 8 }) {
                back += 1;
            }
            if energies.windows(2).any(|w| (w[1] - w[0]).abs() > 0.2) {
                leaps += 1;
            }
        }
    }
    // (some genres have no neighbour that can go the way: a few morphs must still turn)
    assert!(back * 100 < total * 2, "the tempo turns back in {} of {} morphs", back, total);
    assert!(leaps * 100 < total * 2, "the energy leaps in {} of {} morphs", leaps, total);
}
