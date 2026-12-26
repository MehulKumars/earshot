//! A bot that joins your voice channel and writes down who said what. Discord sends each
//! person's voice separately, so names are exact and nobody has to be told apart by sound.
use anyhow::{Context as _, Result};
use earshot_core::{audio::Recorder, clock, config::{self, Config}, ms, session::{copy_out, folder, Session}, transcript::Mark};
use serenity::{all::*, async_trait};
use songbird::{driver::{Channels, DecodeConfig, DecodeMode, SampleRate}, events::{CoreEvent, Event as VoiceEvent, EventContext, EventHandler as VoiceHandler}, SerenityInit};
use std::{collections::{HashMap, HashSet}, path::PathBuf, sync::{Arc, Mutex}, time::Duration};

const TICK: usize = 320; // 20 ms

struct Call {
    s: Session,
    names: HashMap<u64, String>,
    ssrc: HashMap<u32, u64>,
    tracks: HashMap<u64, usize>,
    out: HashSet<u64>,
    wav: Option<Recorder>,
    dir: PathBuf,
    title: String,
    ticks: u64,
    channel: ChannelId,
    text: ChannelId,
}
type Calls = Arc<Mutex<HashMap<GuildId, Call>>>;

fn optout_file() -> PathBuf {
    config::home().join("discord-optout.txt")
}
fn opted_out() -> HashSet<u64> {
    std::fs::read_to_string(optout_file()).unwrap_or_default().lines().filter_map(|l| l.trim().parse().ok()).collect()
}

#[derive(Clone)]
struct Voice {
    guild: GuildId,
    calls: Calls,
}
#[async_trait]
impl VoiceHandler for Voice {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<VoiceEvent> {
        let mut calls = self.calls.lock().unwrap();
        let c = calls.get_mut(&self.guild)?;
        match ctx {
            EventContext::SpeakingStateUpdate(sp) => {
                if let Some(u) = sp.user_id { c.ssrc.insert(sp.ssrc, u.0); }
            }
            EventContext::VoiceTick(t) => c.tick(t.speaking.iter().filter_map(|(k, v)| Some((*k, v.decoded_voice.as_deref()?)))),
            _ => {}
        }
        None
    }
}

impl Call {
    fn tick<'a>(&mut self, speaking: impl Iterator<Item = (u32, &'a [i16])>) {
        let at = self.ticks * TICK as u64;
        self.ticks += 1;
        self.s.length = ms(at);
        let mut mix = [0i32; TICK];
        let mut spoke = HashSet::new();
        for (ssrc, pcm) in speaking {
            // Voices Discord hasn't put a name to yet, and people who opted out, are dropped here
            // and never recorded.
            let Some(&user) = self.ssrc.get(&ssrc) else { continue };
            if self.out.contains(&user) { continue }
            let track = match self.tracks.get(&user) {
                Some(t) => *t,
                None => {
                    let name = self.names.get(&user).cloned().unwrap_or_else(|| format!("User {user}"));
                    let t = self.s.track(Some(name));
                    self.tracks.insert(user, t);
                    t
                }
            };
            let mut d = pcm.to_vec();
            d.resize(TICK, 0);
            for (m, x) in mix.iter_mut().zip(&d) { *m += *x as i32 }
            spoke.insert(track);
            self.s.push(track, at, d);
        }
        // Silence keeps quiet tracks on the clock, so their last words get finished.
        for t in self.tracks.values().filter(|t| !spoke.contains(t)) {
            self.s.push(*t, at, vec![0; TICK]);
        }
        if let Some(w) = &mut self.wav {
            let _ = w.write(mix.iter().map(|&x| x.clamp(i16::MIN as i32, i16::MAX as i32) as i16));
        }
        if self.ticks % 5 == 0 { self.s.poll() }
        if self.ticks % 500 == 0 {
            if let Some(w) = &mut self.wav { let _ = w.flush(); }
            let _ = self.s.autosave(&self.dir, &self.title);
        }
    }

    /// Blocking: waits for the last words, then writes the files.
    fn finish(mut self, cfg: &Config) -> Result<String> {
        self.s.end(|| {});
        self.s.save(&self.dir, &self.title)?;
        let mut note = String::new();
        if let Some(w) = self.wav.take() {
            if cfg.keep_audio || self.s.problem.is_some() || !self.s.t.missing.is_empty() { w.finish()?; } else { drop(w); std::fs::remove_file(self.dir.join("audio.wav"))? }
        }
        if let Some(p) = &self.s.problem { note = format!(" Transcription had a problem: {p}.") }
        std::fs::write(config::home().join("last.txt"), self.dir.display().to_string())?;
        if let Err(e) = copy_out(cfg, &self.dir) { note += &format!(" Not copied: {e:#}.") }
        Ok(format!("Saved {} of \"{}\", {} words.{note}", clock(self.s.length), self.title, self.s.t.words()))
    }
}

struct Bot {
    cfg: Config,
    calls: Calls,
    owner: Mutex<Option<UserId>>,
}

impl Bot {
    async fn listen(&self, ctx: &Context, c: &CommandInteraction) -> Result<String> {
        let guild = c.guild_id.context("use this in a server")?;
        let (channel, mut names, title, people) = {
            let g = ctx.cache.guild(guild).context("still starting up, try again in a moment")?;
            let ch = g.voice_states.get(&c.user.id).and_then(|v| v.channel_id).context("join a voice channel first")?;
            let names: HashMap<u64, String> = g.members.iter().map(|(id, m)| (id.get(), m.display_name().to_string())).collect();
            let people: Vec<UserId> = g.voice_states.values().filter(|v| v.channel_id == Some(ch)).map(|v| v.user_id).collect();
            (ch, names, format!("Discord {}", g.channels.get(&ch).map(|c| c.name.as_str()).unwrap_or("call")), people)
        };
        for p in people.into_iter().filter(|p| !names.contains_key(&p.get())).collect::<Vec<_>>() {
            if let Ok(m) = guild.member(ctx, p).await { names.insert(p.get(), m.display_name().to_string()); }
        }
        if self.calls.lock().unwrap().contains_key(&guild) { return Ok("I'm already recording. Use /stop first.".into()) }
        // Tell the room before anything is recorded. If that can't be posted, don't record.
        c.channel_id.say(&ctx.http, format!("🔴 Recording and transcribing <#{channel}> for {}. Use /optout and your voice is left out.", c.user.mention()))
            .await.context("I can't post in this channel, so I can't tell people they're being recorded")?;
        let s = Session::new(&self.cfg, config::soniox_key());
        let dir = folder(&self.cfg, &s.started, &title);
        std::fs::create_dir_all(&dir)?;
        let wav = Recorder::new(&dir.join("audio.wav"), 1)?;
        self.calls.lock().unwrap().insert(guild, Call {
            s, names, ssrc: HashMap::new(), tracks: HashMap::new(), out: opted_out(), wav: Some(wav), dir: dir.clone(), title, ticks: 0, channel, text: c.channel_id,
        });
        let sb = songbird::get(ctx).await.unwrap();
        let v = Voice { guild, calls: self.calls.clone() };
        {
            // Handlers go on before joining, because names arrive in the first moments.
            let call = sb.get_or_insert(guild);
            let mut h = call.lock().await;
            h.remove_all_global_events();
            h.add_global_event(CoreEvent::SpeakingStateUpdate.into(), v.clone());
            h.add_global_event(CoreEvent::VoiceTick.into(), v);
        }
        if let Err(e) = sb.join(guild, channel).await {
            self.calls.lock().unwrap().remove(&guild);
            let _ = sb.remove(guild).await;
            let _ = std::fs::remove_dir_all(dir);
            return Err(e).context("I couldn't join the voice channel");
        }
        Ok("Listening. Use /stop when you're done.".into())
    }

    async fn stop(&self, ctx: &Context, guild: GuildId) -> Result<String> {
        let _ = songbird::get(ctx).await.unwrap().remove(guild).await;
        let call = self.calls.lock().unwrap().remove(&guild).context("I'm not recording")?;
        let cfg = self.cfg.clone();
        tokio::task::spawn_blocking(move || call.finish(&cfg)).await?
    }

    async fn run(&self, ctx: &Context, c: &CommandInteraction) -> Result<String> {
        let owner = *self.owner.lock().unwrap();
        if matches!(c.data.name.as_str(), "listen" | "stop" | "mark") && Some(c.user.id) != owner {
            return Ok("Only the bot's owner can do that.".into());
        }
        match c.data.name.as_str() {
            "listen" => self.listen(ctx, c).await,
            "stop" => self.stop(ctx, c.guild_id.context("use this in a server")?).await,
            "mark" => {
                let note = c.data.options.first().and_then(|o| o.value.as_str()).unwrap_or("").to_string();
                let mut calls = self.calls.lock().unwrap();
                let call = c.guild_id.and_then(|g| calls.get_mut(&g)).context("I'm not recording")?;
                let at = call.s.length;
                call.s.t.marks.push(Mark { at, note });
                Ok(format!("Marked {}.", clock(at)))
            }
            cmd => {
                let leave = cmd == "optout";
                let mut set = opted_out();
                if leave { set.insert(c.user.id.get()); } else { set.remove(&c.user.id.get()); }
                std::fs::write(optout_file(), set.iter().map(|u| format!("{u}\n")).collect::<String>())?;
                for call in self.calls.lock().unwrap().values_mut() { call.out = set.clone() }
                Ok(if leave { "From now on your voice isn't recorded or transcribed. Use /optin to undo." } else { "Your voice will be transcribed again." }.into())
            }
        }
    }
}

#[async_trait]
impl EventHandler for Bot {
    async fn ready(&self, ctx: Context, r: Ready) {
        if let Ok(app) = ctx.http.get_current_application_info().await {
            *self.owner.lock().unwrap() = app.owner.map(|o| o.id);
        }
        let cmd = |n: &str, d: &str| CreateCommand::new(n).description(d);
        let list = vec![
            cmd("listen", "Record and transcribe your voice channel"), cmd("stop", "Stop and save the transcript"),
            cmd("mark", "Flag this moment").add_option(CreateCommandOption::new(CommandOptionType::String, "note", "What it's about")),
            cmd("optout", "Leave your voice out of recordings"), cmd("optin", "Allow your voice in recordings again"),
        ];
        if let Err(e) = Command::set_global_commands(&ctx.http, list).await { eprintln!("Couldn't register commands: {e}") }
        println!("{} is ready. Join a voice channel and use /listen.", r.user.name);
        println!("Invite it with: https://discord.com/oauth2/authorize?client_id={}&scope=bot%20applications.commands&permissions=1051648", r.application.id);
    }
    async fn interaction_create(&self, ctx: Context, i: Interaction) {
        let Interaction::Command(c) = i else { return };
        if c.defer_ephemeral(&ctx.http).await.is_err() { return }
        let text = self.run(&ctx, &c).await.unwrap_or_else(|e| format!("That didn't work: {e:#}."));
        let _ = c.edit_response(&ctx.http, EditInteractionResponse::new().content(text)).await;
    }
    /// People who join later get a name too, and the bot leaves with the last person.
    async fn voice_state_update(&self, ctx: Context, _: Option<VoiceState>, new: VoiceState) {
        let Some(guild) = new.guild_id else { return };
        let (text, empty) = {
            let mut calls = self.calls.lock().unwrap();
            let Some(call) = calls.get_mut(&guild) else { return };
            if let Some(m) = &new.member { call.names.insert(new.user_id.get(), m.display_name().to_string()); }
            let me = ctx.cache.current_user().id;
            let Some(g) = ctx.cache.guild(guild) else { return };
            let people = g.voice_states.values().filter(|v| v.channel_id == Some(call.channel) && v.user_id != me).count();
            (call.text, people == 0)
        };
        if empty {
            if let Ok(t) = self.stop(&ctx, guild).await { let _ = text.say(&ctx.http, format!("Everyone left. {t}")).await; }
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cfg = Config::load()?;
    if std::env::args().nth(1).as_deref() == Some("token") {
        println!("Paste your Discord bot token and press Enter. It won't show.");
        config::save_secret("discord", &rpassword::read_password()?)?;
        println!("Saved in your system's password store. Now run: earshot-discord");
        return Ok(());
    }
    let token = config::secret("discord", "DISCORD_TOKEN").context("no bot token yet. Run: earshot-discord token")?;
    if config::soniox_key().is_none() { eprintln!("No Soniox key yet, so calls are recorded but not transcribed. Run: earshot key") }
    let voice = songbird::Config::default().decode_mode(DecodeMode::Decode(DecodeConfig::new(Channels::Mono, SampleRate::Hz16000)));
    let calls: Calls = Default::default();
    let bot = Bot { cfg: cfg.clone(), calls: calls.clone(), owner: Mutex::new(None) };
    let mut client = Client::builder(&token, GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES)
        .event_handler(bot).register_songbird_from_config(voice).await?;
    let shards = client.shard_manager.clone();
    tokio::spawn(async move { let _ = tokio::signal::ctrl_c().await; shards.shutdown_all().await; });
    let r = client.start().await;
    // Ctrl+C in the middle of a call still saves it.
    let open: Vec<Call> = calls.lock().unwrap().drain().map(|(_, c)| c).collect();
    for c in open { println!("{}", tokio::task::block_in_place(|| c.finish(&cfg))?) }
    tokio::time::sleep(Duration::from_millis(100)).await;
    Ok(r?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unnamed_and_opted_out_voices_are_never_recorded() {
        let home = std::env::temp_dir().join(format!("earshot-bot-{}", std::process::id()));
        std::env::set_var("EARSHOT_HOME", &home);
        let cfg = Config::load().unwrap();
        let mut c = Call {
            s: Session::new(&cfg, None), names: HashMap::from([(1, "Neha".into()), (2, "Kabir".into())]), ssrc: HashMap::from([(10, 1), (20, 2)]),
            tracks: HashMap::new(), out: HashSet::from([2]), wav: Some(Recorder::new(&home.join("audio.wav"), 1).unwrap()),
            dir: home.clone(), title: "t".into(), ticks: 0, channel: 1.into(), text: 1.into(),
        };
        let (a, b, x) = (vec![100i16; TICK], vec![7000i16; TICK], vec![9000i16; TICK]);
        for _ in 0..50 { c.tick([(10, &a[..]), (20, &b[..]), (30, &x[..])].into_iter()) }
        assert_eq!(c.tracks.keys().copied().collect::<Vec<_>>(), [1]);
        c.wav.as_mut().unwrap().flush().unwrap();
        let bytes = std::fs::read(home.join("audio.wav")).unwrap();
        assert!(bytes[44..].chunks(2).all(|s| i16::from_le_bytes([s[0], s[1]]) == 100));
        assert_eq!(c.s.length, 980);
        std::fs::remove_dir_all(home).unwrap();
    }
}
