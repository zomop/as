//! Username candidate generation.
//!
//! Candidates come from three sources:
//!
//! 1. a curated vocabulary (words, initialisms, chemical symbols, country codes);
//! 2. single characters (letters, digits and the few keyboard signs puh.gg allows);
//! 3. phonotactic "brandable" patterns such as `CVC`, `CVCV` or `CVCC`.
//!
//! Everything is filtered to 1-4 characters, de-duplicated, screened against a
//! blocklist and classified. The output is deterministic: the same
//! configuration always yields the same candidates in the same order.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use crate::ranking;

/// Shortest username the generator emits.
pub const MIN_LENGTH: usize = 1;
/// Longest username the generator emits.
pub const MAX_LENGTH: usize = 4;

/// Keyboard signs puh.gg accepts in a username (besides letters and digits).
pub const ALLOWED_SYMBOLS: &str = "$!._-";

/// How many generated (non-dictionary) candidates are kept per length.
/// Index 0 and 1 are unused because patterns start at two characters.
pub const DEFAULT_BRANDABLE_CAPS: [usize; MAX_LENGTH + 1] = [0, 0, 150, 1500, 3000];

/// Minimum ranking score a generated candidate must reach to be kept.
pub const MIN_BRANDABLE_SCORE: [i32; MAX_LENGTH + 1] = [0, 0, 50, 40, 30];

/// What kind of meaning a candidate carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    /// A single letter, e.g. `x`.
    Letter,
    /// A single digit, e.g. `7`.
    Digit,
    /// A single keyboard sign, e.g. `$`.
    Symbol,
    /// A well-known abbreviation, e.g. `api`.
    Initialism,
    /// A dictionary word in English or another widely spoken language.
    Word,
    /// A chemical element symbol, e.g. `au`.
    Element,
    /// An ISO 3166-1 alpha-2 country code, e.g. `jp`.
    Country,
    /// A pronounceable invented name built from phonotactic patterns.
    Brandable,
    /// A meaningful letter/digit combination, e.g. `4u`.
    Alphanumeric,
}

impl Category {
    /// Every category, in declaration order.
    pub const ALL: [Category; 9] = [
        Category::Letter,
        Category::Digit,
        Category::Symbol,
        Category::Initialism,
        Category::Word,
        Category::Element,
        Category::Country,
        Category::Brandable,
        Category::Alphanumeric,
    ];

    /// Stable lowercase identifier used in files and on the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            Category::Letter => "letter",
            Category::Digit => "digit",
            Category::Symbol => "symbol",
            Category::Initialism => "initialism",
            Category::Word => "word",
            Category::Element => "element",
            Category::Country => "country",
            Category::Brandable => "brandable",
            Category::Alphanumeric => "alphanumeric",
        }
    }

    /// Parses an identifier produced by [`Category::as_str`].
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|category| category.as_str() == value)
    }
}

/// A generated username together with its category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub username: String,
    pub category: Category,
}

/// Controls which candidates the generator produces.
#[derive(Debug, Clone)]
pub struct GeneratorConfig {
    /// Shortest candidate to emit (1-4).
    pub min_len: usize,
    /// Longest candidate to emit (1-4).
    pub max_len: usize,
    /// Categories to keep; `None` keeps all of them.
    pub categories: Option<BTreeSet<Category>>,
    /// Per-length cap for generated (non-dictionary) candidates.
    pub brandable_caps: [usize; MAX_LENGTH + 1],
}

impl Default for GeneratorConfig {
    fn default() -> Self {
        Self {
            min_len: MIN_LENGTH,
            max_len: MAX_LENGTH,
            categories: None,
            brandable_caps: DEFAULT_BRANDABLE_CAPS,
        }
    }
}

impl GeneratorConfig {
    /// Validates the length window.
    pub fn validate(&self) -> Result<(), String> {
        if self.min_len < MIN_LENGTH || self.max_len > MAX_LENGTH || self.min_len > self.max_len {
            return Err(format!(
                "length range must satisfy {MIN_LENGTH} <= min <= max <= {MAX_LENGTH} (got {}..={})",
                self.min_len, self.max_len
            ));
        }
        Ok(())
    }
}

/// Builds the candidate pool.
#[derive(Debug, Clone)]
pub struct Generator {
    config: GeneratorConfig,
}

impl Generator {
    pub fn new(config: GeneratorConfig) -> Self {
        Self { config }
    }

    /// Generates every candidate allowed by the configuration, sorted by username.
    pub fn generate(&self) -> Vec<Candidate> {
        let vocab = vocab();
        let mut pool: BTreeMap<String, Category> = BTreeMap::new();

        for name in singles() {
            pool.insert(name.to_string(), classify(name));
        }
        for (name, category) in vocab.dictionary() {
            pool.entry(name.to_string()).or_insert(category);
        }
        for name in &vocab.alphanumerics {
            pool.entry(name.to_string())
                .or_insert(Category::Alphanumeric);
        }

        let brandable: Vec<Candidate> = brandable_patterns()
            .into_iter()
            .filter(|name| !pool.contains_key(name) && !is_blocked(name))
            .map(|username| Candidate {
                username,
                category: Category::Brandable,
            })
            .collect();
        for candidate in cap_brandable(brandable, &self.config.brandable_caps) {
            pool.insert(candidate.username, candidate.category);
        }

        pool.into_iter()
            .filter(|(name, category)| self.accepts(name, *category))
            .map(|(username, category)| Candidate { username, category })
            .collect()
    }

    fn accepts(&self, name: &str, category: Category) -> bool {
        let len = name.chars().count();
        let length_ok = len >= self.config.min_len && len <= self.config.max_len;
        let category_ok = self
            .config
            .categories
            .as_ref()
            .map_or(true, |set| set.contains(&category));
        length_ok && category_ok && !is_blocked(name)
    }
}

impl Default for Generator {
    fn default() -> Self {
        Self::new(GeneratorConfig::default())
    }
}

/// Returns `true` when `name` could be a puh.gg username of 1-4 characters.
pub fn is_valid_shape(name: &str) -> bool {
    let len = name.chars().count();
    (MIN_LENGTH..=MAX_LENGTH).contains(&len)
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ALLOWED_SYMBOLS.contains(c))
}

/// Normalises user input to the shape the generator works with.
pub fn normalize(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// Classifies any short name. Unknown names fall back to `Brandable`
/// (letters only) or `Alphanumeric` (contains a digit).
pub fn classify(name: &str) -> Category {
    let name = normalize(name);
    let vocab = vocab();
    let mut chars = name.chars();
    if let (Some(first), None) = (chars.next(), chars.next()) {
        return if first.is_ascii_lowercase() {
            Category::Letter
        } else if first.is_ascii_digit() {
            Category::Digit
        } else {
            Category::Symbol
        };
    }
    let key = name.as_str();
    if vocab.initialisms.contains(key) {
        Category::Initialism
    } else if vocab.words.contains(key) {
        Category::Word
    } else if vocab.elements.contains(key) {
        Category::Element
    } else if vocab.countries.contains(key) {
        Category::Country
    } else if name.bytes().any(|b| b.is_ascii_digit()) {
        Category::Alphanumeric
    } else {
        Category::Brandable
    }
}

/// Names that must never be suggested (profanity, slurs, explicit or
/// extremist terms, and common obfuscations of them).
pub fn is_blocked(name: &str) -> bool {
    vocab().blocked.contains(normalize(name).as_str())
}

/// Names with a negative or unpleasant connotation. They are still generated
/// but the ranking penalises them.
pub fn is_negative(name: &str) -> bool {
    vocab().negative.contains(normalize(name).as_str())
}

fn singles() -> Vec<&'static str> {
    "abcdefghijklmnopqrstuvwxyz0123456789"
        .chars()
        .chain(ALLOWED_SYMBOLS.chars())
        .map(single_str)
        .collect()
}

/// Returns the one-character string for an ASCII character without allocating.
fn single_str(c: char) -> &'static str {
    ASCII[usize::from(c as u8)]
}

const ASCII: [&str; 128] = [
    "\0", "\u{1}", "\u{2}", "\u{3}", "\u{4}", "\u{5}", "\u{6}", "\u{7}", "\u{8}", "\t", "\n",
    "\u{b}", "\u{c}", "\r", "\u{e}", "\u{f}", "\u{10}", "\u{11}", "\u{12}", "\u{13}", "\u{14}",
    "\u{15}", "\u{16}", "\u{17}", "\u{18}", "\u{19}", "\u{1a}", "\u{1b}", "\u{1c}", "\u{1d}",
    "\u{1e}", "\u{1f}", " ", "!", "\"", "#", "$", "%", "&", "'", "(", ")", "*", "+", ",", "-", ".",
    "/", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", ":", ";", "<", "=", ">", "?", "@", "A",
    "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T",
    "U", "V", "W", "X", "Y", "Z", "[", "\\", "]", "^", "_", "`", "a", "b", "c", "d", "e", "f", "g",
    "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
    "{", "|", "}", "~", "\u{7f}",
];

// ---------------------------------------------------------------------------
// Vocabulary
// ---------------------------------------------------------------------------

struct Vocab {
    initialisms: BTreeSet<&'static str>,
    words: BTreeSet<&'static str>,
    elements: BTreeSet<&'static str>,
    countries: BTreeSet<&'static str>,
    alphanumerics: BTreeSet<&'static str>,
    blocked: BTreeSet<&'static str>,
    negative: BTreeSet<&'static str>,
}

impl Vocab {
    fn build() -> Self {
        let shaped = |text: &'static str| -> BTreeSet<&'static str> {
            text.split_whitespace()
                .filter(|word| is_valid_shape(word))
                .collect()
        };
        let raw =
            |text: &'static str| -> BTreeSet<&'static str> { text.split_whitespace().collect() };
        let mut words = shaped(WORDS_2);
        words.extend(shaped(WORDS_3));
        words.extend(shaped(WORDS_4));
        words.extend(shaped(INTL_2));
        words.extend(shaped(INTL_3));
        words.extend(shaped(INTL_4));
        Self {
            initialisms: shaped(INITIALISMS),
            words,
            elements: shaped(ELEMENTS),
            countries: shaped(COUNTRIES),
            alphanumerics: shaped(ALPHANUMERICS),
            blocked: raw(BLOCKED),
            negative: shaped(NEGATIVE),
        }
    }

    /// Dictionary entries with their category, in precedence order.
    fn dictionary(&self) -> Vec<(&'static str, Category)> {
        let mut out = Vec::new();
        for name in &self.initialisms {
            out.push((*name, Category::Initialism));
        }
        for name in &self.words {
            out.push((*name, Category::Word));
        }
        for name in &self.elements {
            out.push((*name, Category::Element));
        }
        for name in &self.countries {
            out.push((*name, Category::Country));
        }
        out
    }
}

fn vocab() -> &'static Vocab {
    static VOCAB: OnceLock<Vocab> = OnceLock::new();
    VOCAB.get_or_init(Vocab::build)
}

const WORDS_2: &str = "\
ad ah am an as at aw ax ay be by do eh ex go ha he hi id if in is it ma me my no of oh ok on or ox pi qi re so to up us we ya ye yo";

const WORDS_3: &str = "\
ace act add age ago aid aim air all and ant any ape app arc are arm art ash ask ate awe axe \
bad bag ban bar bat bay bed bee bet big bin bit boa bog bow box boy bra bud bug bun bus but buy \
cab cam can cap car cat cob cod cog con cop cot cow coy cry cub cup cut \
dab dad dam day den dew did die dig dim dip doc dog don dot dry dub due dug duo dye \
ear eat ebb eco eel egg ego elf elm emu end era err eve ewe eye \
fab fan far fat fax fed fee fen few fig fin fir fit fix flu fly foe fog for fox fry fun fur \
gab gag gal gap gas gel gem get gig gin gnu god got gum gun gut guy gym \
had hag ham has hat hay hem hen her hey hid him hip his hit hob hog hop hot hub hue hug hum hut \
ice icy ill imp ink inn ion ire irk its ivy \
jab jag jam jar jaw jay jet jib jig job jog jot joy jug \
keg key kid kin kit koi \
lab lad lag lap law lax lay led leg let lid lie lip lit lob log lot low lug lux \
mad mag man map mar mat max may men met mid mix mob mod mom mop mud mug \
nab nag nap nay neo net new nib nil nip nit nod nor not now nub nun nut \
oak oar oat odd ode off oft ohm oil old one opt orb ore our out ova owe owl own \
pad pal pan par paw pay pea peg pen pep per pet pew pie pig pin pip pit ply pod poi pop pot pow pro pry pub pug pun pup put \
rad rag ram ran rap rat raw ray red rep rib rid rig rim rip rob rod roe rot row rub rug rum run rut rye \
sac sad sag sap sat saw sax say sea sec see set sew she shy sin sip sir sit six ski sky sly sob son sop sow soy spa spy sty sub sue sum sun sup \
tab tad tag tan tap tar tax tea ten the thy tic tie tin tip toe ton too top tot tow toy try tub tug two \
urn use \
van vat vet vex via vie vim vow \
wad wag wan war was wax way web wed wee wet who why wig win wit woe wok won woo wow wry \
yak yam yap yaw yea yes yet yew yin yip you \
zap zed zen zig zip zit zoo";

const WORDS_4: &str = "\
able ache acid acre acts adds aero aged ages aide aims airs airy ajar akin alas ally aloe also alto amid ammo anew anti ants apex arch area aria army arts atop aunt aura auto avid away awry axis axle \
baby back bade bags bail bait bake bald bale ball balm band bane bang bank bare bark barn bars base bash bask bass bath bats bays bead beak beam bean bear beat beds beef been beep bees beet bell belt bend bent best beta bets bias bide bike bile bill bind bird bite bits blob blog blot blow blue blur boar boat body bogs boil bold bolt bomb bond bone book boom boon boot bore born boss both bout bowl bows boys brag brew brim brow buck buds buff bugs bulb bulk bull bump buoy burn burp bury bush bust busy buzz byte \
cafe cage cake calf call calm came camp cane cans cape caps card care cars cart case cash cask cast cats cave cell cent chap char chat chef chew chic chin chip chop cite city clad clam clan clap claw clay clip clod clog club clue coal coat coax code cogs coil coin cold colt comb come cone cook cool coop cope copy cord core cork corn cost cosy cove cowl cozy crab crag cram crew crib crop crow cube cubs cuff cull cult cups curb cure curl curt cusp cute cuts cyan \
dale dame damp dams dare dark darn dart dash data date dawn days daze dead deaf deal dean dear debt deck deed deem deep deer defy deli demo dens dent deny desk dial dice died dies diet digs dime dine ding dips dire dirt disc dish disk dive dock docs does dogs dole doll dome done doom door dorm dose dote dots dove down doze drab drag dram draw drew drip drop drum dual duck duct dude duds duel dues duet dull duly dumb dump dune dunk dusk dust duty dyad dyed dyes \
each earl earn ears ease east easy eats echo edge edit eels eggs egos else emit ends envy epic ergo etch euro even ever evil exam exit expo eyed eyes \
face fact fade fail fair fake fall fame fang fans fare farm fast fate faux fawn faze fear feat feed feel fees feet fell felt fend fern fest feud figs file fill film find fine fins fire firm fish fist fits five flag flap flat flaw flax flay flea fled flee flew flex flip flit floe flog flop flow flue flux foal foam foes foil fold folk fond font food fool foot ford fore fork form fort foul four fowl fray free fret frog from fuel full fume fund funk furs fury fuse fuss fuzz \
gaff gain gala gale game gang garb gash gasp gate gave gawk gaze gear geek gems gene gent germ gets gift gild gill gilt gird girl gist give glad glee glen glib glob glow glue glum glut gnat gnaw goad goal goat gods goes gold golf gone gong good gore gosh gout gown grab grad gram gray grew grey grid grim grin grip grit grow grub gull gulp gums guns guru gush gust guys \
hack hail hair hale half hall halo halt hams hand hang hard hare hark harm harp hash hasp hate hats haul have hawk haze hazy head heal heap hear heat heed heel heir held helm help hens herb herd here hero hers hewn hide high hike hill hilt hind hint hips hire hiss hits hive hoax hold hole holy home hone honk hood hoof hook hoop hoot hope hops horn hose host hour howl hubs hues huff huge hugs hulk hull hums hung hunt hurl hurt hush husk huts hymn hype \
iced icon idea idle idly idol inch info inks inky inns into ions iota iris iron isle itch item \
jabs jack jade jail jams jars java jaws jays jazz jean jeep jest jets jigs jinx jobs join joke jolt joys judo jugs jump june junk jury just jute \
kale keen keep kelp kept keys kick kids kill kiln kilo kilt kind king kink kits kiwi knee knew knit knob knot know \
labs lace lack lads lady laid lair lake lamb lame lamp land lane laps lark lash lass last late lava lawn laws lays lazy lead leaf leak lean leap left legs lend lens lent less lest levy liar lice lick lids lied lies life lift like lily limb lime limp line link lint lion lips list live load loaf loam loan lobe lock lode loft logo logs lone long look loom loon loop loot lord lore lose loss lost lots loud love lows luck lull lump luna lune lung lure lurk lush lute lynx \
mace made magi maid mail maim main make male mall malt mama mane many maps mare mark mars mart mash mask mass mate math mats mayo maze mead meal mean meat meek meet meld melt memo mend menu meow mere mesh mess meta mica mice midi mile milk mill mime mind mine mini mink mint mire miss mist mite mitt moan moat mobs mock mode mods mojo mold mole molt monk mono mood moon moor moot mope more moss most moth move much muck mugs mule mull muse mush musk must mute mutt myth \
naan nail name nape naps navy near neat neck need neon nerd nest nets news newt next nice nick nine node nods none nook noon norm nose nosy note noun nova nude nuke null numb nuns nuts \
oaks oars oath oats obey oboe odds odes odor offs ogre oils oily okay okra omen omit once ones only onto onus onyx ooze opal open opus oral orbs orca ores oust outs oval oven over owed owes owls owns oxen \
pace pack pact pads page paid pail pain pair pale palm pals pane pang pans pant papa pare park part pass past path pats pave pawn paws pays peak peal pear peas peat peck peek peel peep peer pegs pelt pens pent perk perm pert pest pets pews phew pics pier pies pigs pike pile pill pine ping pink pins pint pipe pips pith pits pity plan play plea pled plod plop plot plow ploy plug plum plus pods poem poet poke pole poll polo pomp pond pony pool poor pope pops pore pork port pose posh post pour pout pray prep prey prim prod prom prop prow pubs puck puff pugs pull pulp pump punk puns punt puny pups pure purl purr push puts putt \
quad quay quit quiz \
race rack raft rage raid rail rain rake ramp rams rang rank rant raps rapt rare rash rasp rate rave rays read real ream reap rear redo reds reed reef reel refs rein rely rend rent repo reps rest ribs rice rich ride rids rife riff rift rigs rime rims rind ring rink riot ripe rips rise risk rite road roam roar robe robs rock rode rods role roll romp roof rook room root rope rose rosy rote rout rove rows ruby rude rugs ruin rule rump rung runs runt ruse rush rust ruts \
sack safe saga sage said sail sake sale salt same sand sane sang sank saps sash sass save saws says scan scar seal seam sear seas seat sect seed seek seem seen seep sees self sell semi send sent sets sewn shad sham shed shoe shoo shop shot show shun shut sick side sift sigh sign silk sill silo silt sine sing sink sins sips sire site sits size skew skid skim skin skip skis skit slab slag slam slap slat slay sled slew slid slim slip slit slob slog slop slot slow slug slur smog smug snag snap snip snob snow snub snug soak soap soar sobs sock soda sofa soft soil sold sole solo some song soon soot sore sort soul soup sour sown span spar spec sped spin spit spot spry spud spun spur stab stag star stat stay stem step stir stop stow stub stud stun subs such suds sued sues suit sulk sumo sung sunk suns sure surf swab swag swam swan swap swat sway swim sync \
tabs tack taco tact tail take tale talk tall tame tamp tans tank tape taps tarp tart task taut taxi teal team tear teas tech teem teen tell temp tend tens tent term tern test text than that thaw thee them then they thin this thou thug thus tick tide tidy tied tier ties tile till tilt time tine tins tint tiny tips tire toad toes tofu toga toil told toll tomb tome tone tons took tool toot tops tore torn tort toss tote tour tout town toys tram trap tray tree trek trim trio trip trot true tuba tube tubs tuck tuft tugs tuna tune turf turn tusk tutu twit type typo \
ugly undo unit unto upon urge urns used user uses \
vain vale vane vans vary vase vast vats veal veer veil vein vend vent verb very vest veto vets vial vibe vice view vile vine visa vise void volt vote vows \
wade wage wags waif wail wait wake walk wall wand wane want ward ware warm warn warp wars wart wary wash wasp wave wavy waxy ways weak wean wear webs weds weed week weep weld well welt went wept were west wets wham what when whet whim whip whir whiz whom wick wide wife wigs wild will wilt wily wind wine wing wink wins wipe wire wiry wise wish wisp with woes woke wolf wont wood woof wool word wore work worm worn wove wrap wren writ \
yaks yams yank yard yarn yawn yeah year yell yelp yeti yoga yogi yoke yolk your yule yurt \
zany zeal zero zest zinc zing zone zoom zoos larp";

const INTL_2: &str = "\
ai el la le lo un il je tu ou et es si eu de da di du mi su ko ka ki ne ni na nu te ta ti mo mu yu wa wo sa se ri ru ro ra li lu ay ev at on az iz";

const INTL_3: &str = "\
amo sol mar luz paz rio ola ave pez oso pan sal uva mes dia hoy dos mil rey ley voz red sed ver ser dar mal uno una con sin por que los las del mas muy tan \
und der die das ist ein aus mit auf von dem den sie wir ihr man was wie wer gut tag mut \
les des une est pas qui sur moi toi lui eux bon eau feu mer vie vin \
che non per gli dei dal nel sul tra fra mio tuo suo noi voi \
nao sim uns ele ela nos vos bem mau lua ceu cao pao \
kai rei mei yui aoi rin len shu eri amu mao noa ryu ken koi umi asa ume aka oni zen tao chi \
han nam san mul bul bam nal set dul \
apa air api teh ibu tua \
hej hei hai \
fil ada sis kar yer ruh dil kan kas ses buz kum \
mor gri bir iki yol kol can sev iyi bin";

const INTL_4: &str = "\
amor vida casa gato hola luna rosa azul rojo flor tres ayer bien gran mano ojos pelo cara boca dedo hora isla lobo toro pato rana mono taco sopa lima mora pera coco maiz ciao \
yoru yume kaze neko sama hana yuki kira miku riku tora sora nami hina mika kumo kami yama kawa take kiku nagi haru saki yuzu koto sumi tori dojo judo sumo baka nani kazu taku mizu \
bene male mare sole sera cane lupo orso pane vino nero \
doce ouro \
tout tous mais plus dans avec pour vous nous elle cher vrai beau joli doux fort rond bleu vert noir gris rose ciel lune jour nuit pain \
nein doch lieb haus auto bier wein brot baum berg wald meer luft erde mond jahr zeit frau mann kind sohn buch lied tanz ball herz frei welt land dorf hund wahr viel \
kita kamu saya bumi buku ikan kota laut kopi nasi ayam sapi kuda pagi sore adik \
kedi yedi film spor oyun okul kurt plaj kamp otel kafe tren gemi tepe vadi dolu uzay umut kalp isim kilo kaya deri ipek dost aile evet";

const INITIALISMS: &str = "\
ai ar vr xr mr ms dr dj mc tv pc hq id ip io os ui ux hr pr qa ev ml dl ac dc am fm og op gg ez im ig yt fb tg dm hp mp xp ap uk eu un us vc lp gp iq \
vip ceo cto cfo coo api app cpu gpu ram ssd url seo sql ssh svg xml php css aws gcp nft dao btc eth sol nba nfl mlb nhl bmw kfc dna rna usa who fbi cia gdp gpa phd mba diy faq eta atm pin sim gps vpn sdk ide cli gui lan wan dns tcp udp ftp ssl tls jwt nfc led lcd uhd hdr fps rpg mmo rts dlc p2p b2b b2c c2c kyc aml ipo etf ira crm erp roi ctr cpc cpm sem ppc ads ugc nlp llm gpt agi tts stt ocr asr vfx sfx cgi cad cam cnc pcb nas iot mcu plc pki crl scp nfs smb san das kvm xen ibm sap pos ble uwb leo geo sat lte qam snr ber fec mac phy dsl hfc pbx sip rtp hls cdn nat arp bgp rip sla qos ttl mtu usb vga dvi rgb w3c rfc hft nav aum irr npv var cfa cpa cfp msc bsc ufc wwe wwf ioc pga atp wta pvp pve npc kda dps mid top bot afk brb irl lol lfg lfp mvp omg idk imo tbh ngl smh fyi tba tbd tbc xss iso \
http html json yaml rest ajax cors wsdl scsi bios uefi nvme sata pcie dram sram fpga asic gpio rfid gnss voip smtp imap pop3 sftp csrf hmac sasl unix ruby perl java node sass scss nuxt vite gulp hugo nasa nato ietf ieee ansi asap rsvp glhf ggwp imho fomo yolo hodl ncaa moba saml oidc mimo ofdm isdn pstn mpls quic ospf dash ldap ikea uefa fifa cmyk";

const ELEMENTS: &str = "\
he li be ne na mg al si cl ar ca sc ti cr mn fe co ni cu zn ga ge as se br kr rb sr zr nb mo tc ru rh pd ag cd in sn sb te xe cs ba la ce pr nd pm sm eu gd tb dy ho er tm yb lu hf ta re os ir pt au hg tl pb bi po at rn fr ra ac th pa np pu am cm bk cf es fm md no lr rf db sg bh hs mt ds rg cn nh fl mc lv ts og";

const COUNTRIES: &str = "\
ad ae af ag ai al am ao aq ar as at au aw ax az ba bb bd be bf bg bh bi bj bl bm bn bo bq br bs bt bv bw by bz ca cc cd cf cg ch ci ck cl cm cn co cr cu cv cw cx cy cz de dj dk dm do dz ec ee eg eh er es et fi fj fk fm fo fr ga gb gd ge gf gg gh gi gl gm gn gp gq gr gs gt gu gw gy hk hm hn hr ht hu id ie il im in io iq ir is it je jm jo jp ke kg kh ki km kn kp kr kw ky kz la lb lc li lk lr ls lt lu lv ly ma mc md me mf mg mh mk ml mm mn mo mp mq mr ms mt mu mv mw mx my mz na nc ne nf ng ni nl no np nr nu nz om pa pe pf pg ph pk pl pm pn pr ps pt pw py qa re ro rs ru rw sa sb sc sd se sg sh si sj sk sl sm sn so sr ss st sv sx sy sz tc td tf tg th tj tk tl tm tn to tr tt tv tw tz ua ug um us uy uz va vc ve vg vi vn vu wf ws ye yt za zm zw";

const ALPHANUMERICS: &str = "\
4u 2u u2 b2b g2g h2o co2 o2 n2 x2 2x 3x 4x 5x 3d 5g 6g 7z 1up 2up x86 x64 24h 24k 247 365 360 404 420 1337 99 88 77 42 00 01 1st 2nd 3rd 4th 5th 6th 7th 8th 9th 3am 2am 8bit 1tb 2tb 4k 8k 2k 1k 3g 4g 2g 1g 2fa 4wd 3pl b2c d2c a2a m2m c3po 1v1 2v2 3v3 5v5 2d 4d 16k 32k 64k 1m 2m 5m 10x 100x 99x 2go go2 4go up2 me2 no1 no2 y2k 3m 7up 5hp 2pm 4pm 0x 1x 6x 7x 8x 9x x1 x3 x5 x6 x7 x8 x9 x0 k9 v8 j7 m8 n7 b6 c5 e3 f2 g1 h0 1q 2w 3e 4r 5t 6y 7u 8i 9o 0p";

const NEGATIVE: &str = "\
bad cry die mad rot sad sin sob war woe ill \
dead dirt doom dull dumb evil fail fake fear foul fury gore grim harm hate hurt junk kill lame liar lost mess muck pain pest pity poor rage rude ruin rust sick smog snob sore sour spam stab thug ugly vain vice weak weed worn yell drug";

const BLOCKED: &str = "\
fu ho af \
ass cum fag tit pis sex xxx kkk wtf fuk fck sht dik dck cok cck vag wog yid jap kys fap \
anus arse butt cock crap cums dick dyke fagg fags fcku fkcu fuck fukc fukk fuxk gook heil homo isis japs jizz kike kkkk milf nazi nigg piss poop porn puss rape scum sexy sext shem shit slut spic spik suck thot tits turd twat wank whoe whor yids aids meth coke pimp gimp tard spaz crip dago coon paki stfu 1488";

// ---------------------------------------------------------------------------
// Brandable patterns
// ---------------------------------------------------------------------------

const VOWELS: &[u8] = b"aeiou";
/// Single consonants that can start a syllable.
const ONSET: &[u8] = b"bcdfghjklmnprstvwyz";
/// Single consonants that can end a syllable.
const CODA: &[u8] = b"bcdfgklmnprstxz";
/// Consonants that may start a second syllable.
const MEDIAL: &[u8] = b"bcdfgklmnprstvz";
/// Consonant pairs that can start a syllable.
const ONSET_CLUSTERS: &[&str] = &[
    "bl", "br", "ch", "cl", "cr", "dr", "dw", "fl", "fr", "gh", "gl", "gr", "kl", "kn", "kr", "ph",
    "pl", "pr", "qu", "rh", "sc", "sh", "sk", "sl", "sm", "sn", "sp", "sq", "st", "sw", "th", "tr",
    "tw", "wh", "wr", "zh",
];
/// Consonant pairs that can end a syllable.
const CODA_CLUSTERS: &[&str] = &[
    "ch", "ck", "ct", "ff", "ft", "gh", "ks", "lb", "ld", "lf", "lk", "ll", "lm", "ln", "lp", "lt",
    "lv", "lz", "mb", "mp", "nd", "ng", "nk", "ns", "nt", "nz", "ph", "ps", "pt", "rb", "rc", "rd",
    "rf", "rg", "rk", "rl", "rm", "rn", "rp", "rs", "rt", "rv", "rz", "sh", "sk", "sp", "ss", "st",
    "th", "ts", "tt", "xt", "zz",
];
/// Vowel pairs that read naturally.
const VOWEL_PAIRS: &[&str] = &[
    "ai", "au", "ea", "ee", "ei", "eu", "ia", "ie", "io", "iu", "oa", "oe", "oi", "oo", "ou", "ua",
    "ue", "ui", "uo",
];
/// One slot of a pattern: either a set of single characters or a set of strings.
#[derive(Clone, Copy)]
enum Part<'a> {
    Chars(&'a [u8]),
    Strs(&'a [&'a str]),
}

fn expand(parts: &[Part<'_>]) -> Vec<String> {
    let mut acc = vec![String::new()];
    for part in parts {
        let mut next = Vec::new();
        for base in &acc {
            match part {
                Part::Chars(chars) => {
                    for &c in *chars {
                        let mut s = base.clone();
                        s.push(char::from(c));
                        next.push(s);
                    }
                }
                Part::Strs(strs) => {
                    for piece in *strs {
                        let mut s = base.clone();
                        s.push_str(piece);
                        next.push(s);
                    }
                }
            }
        }
        acc = next;
    }
    acc
}

/// Every string produced by the phonotactic patterns (before filtering).
fn brandable_patterns() -> BTreeSet<String> {
    use Part::{Chars, Strs};

    let mut out = BTreeSet::new();
    // Two characters.
    out.extend(expand(&[Chars(ONSET), Chars(VOWELS)]));
    out.extend(expand(&[Chars(VOWELS), Chars(CODA)]));
    // A bare "qu" has no vowel sound; only "qu" + vowel names are generated.
    out.insert("qu".to_string());
    // Three characters.
    out.extend(expand(&[Chars(ONSET), Chars(VOWELS), Chars(CODA)]));
    out.extend(expand(&[Chars(VOWELS), Chars(ONSET), Chars(VOWELS)]));
    out.extend(expand(&[Chars(ONSET), Strs(VOWEL_PAIRS)]));
    out.extend(expand(&[Chars(VOWELS), Strs(CODA_CLUSTERS)]));
    out.extend(expand(&[Strs(ONSET_CLUSTERS), Chars(VOWELS)]));
    out.extend(expand(&[Strs(VOWEL_PAIRS), Chars(CODA)]));
    // Four characters.
    out.extend(expand(&[
        Chars(ONSET),
        Chars(VOWELS),
        Chars(MEDIAL),
        Chars(VOWELS),
    ]));
    out.extend(expand(&[Chars(ONSET), Chars(VOWELS), Strs(CODA_CLUSTERS)]));
    out.extend(expand(&[Strs(ONSET_CLUSTERS), Chars(VOWELS), Chars(CODA)]));
    out.extend(expand(&[Chars(ONSET), Strs(VOWEL_PAIRS), Chars(CODA)]));
    out.extend(expand(&[Chars(VOWELS), Strs(CODA_CLUSTERS), Chars(VOWELS)]));
    out.extend(expand(&[
        Chars(VOWELS),
        Chars(ONSET),
        Chars(VOWELS),
        Chars(CODA),
    ]));
    out.extend(expand(&[Strs(ONSET_CLUSTERS), Strs(VOWEL_PAIRS)]));
    out.extend(expand(&[Strs(VOWEL_PAIRS), Strs(CODA_CLUSTERS)]));
    out.extend(expand(&[Strs(VOWEL_PAIRS), Chars(ONSET), Chars(VOWELS)]));
    out
}

fn cap_brandable(candidates: Vec<Candidate>, caps: &[usize; MAX_LENGTH + 1]) -> Vec<Candidate> {
    let mut by_len: BTreeMap<usize, Vec<(i32, String)>> = BTreeMap::new();
    for candidate in candidates {
        let len = candidate.username.chars().count();
        if len > MAX_LENGTH {
            continue;
        }
        let score = ranking::score(&candidate.username, Category::Brandable).total();
        if score >= MIN_BRANDABLE_SCORE[len] {
            by_len
                .entry(len)
                .or_default()
                .push((score, candidate.username));
        }
    }

    let mut kept = Vec::new();
    for (len, mut items) in by_len {
        items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        items.truncate(caps[len]);
        kept.extend(items.into_iter().map(|(_, username)| Candidate {
            username,
            category: Category::Brandable,
        }));
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usernames(candidates: &[Candidate]) -> BTreeSet<&str> {
        candidates.iter().map(|c| c.username.as_str()).collect()
    }

    #[test]
    fn documented_examples_are_generated() {
        let candidates = Generator::default().generate();
        let names = usernames(&candidates);
        for example in [
            "ox", "ax", "neo", "lux", "vex", "aero", "lord", "rich", "rare", "void", "larp",
        ] {
            assert!(
                names.contains(example),
                "missing example candidate {example}"
            );
            assert_eq!(
                classify(example),
                Category::Word,
                "{example} should be a word"
            );
        }
    }

    #[test]
    fn every_candidate_is_short_clean_and_unique() {
        let candidates = Generator::default().generate();
        let mut seen = BTreeSet::new();
        for candidate in &candidates {
            let name = candidate.username.as_str();
            assert!(is_valid_shape(name), "invalid shape: {name}");
            assert!(
                name.chars().all(|c| !c.is_ascii_uppercase()),
                "not lowercase: {name}"
            );
            assert!(!is_blocked(name), "blocked candidate generated: {name}");
            assert_eq!(
                classify(name),
                candidate.category,
                "category mismatch for {name}"
            );
            assert!(seen.insert(name.to_string()), "duplicate candidate: {name}");
        }
        assert!(
            candidates.len() > 5_000,
            "pool unexpectedly small: {}",
            candidates.len()
        );
    }

    #[test]
    fn generation_is_deterministic() {
        let first = Generator::default().generate();
        let second = Generator::default().generate();
        assert_eq!(first, second);
    }

    #[test]
    fn length_filter_is_respected() {
        let config = GeneratorConfig {
            min_len: 2,
            max_len: 3,
            ..GeneratorConfig::default()
        };
        let candidates = Generator::new(config).generate();
        assert!(!candidates.is_empty());
        assert!(candidates
            .iter()
            .all(|c| (2..=3).contains(&c.username.chars().count())));
    }

    #[test]
    fn category_filter_is_respected() {
        let mut categories = BTreeSet::new();
        categories.insert(Category::Element);
        let config = GeneratorConfig {
            categories: Some(categories),
            ..GeneratorConfig::default()
        };
        let candidates = Generator::new(config).generate();
        assert!(!candidates.is_empty());
        assert!(candidates.iter().all(|c| c.category == Category::Element));
        assert!(usernames(&candidates).contains("au"));
    }

    #[test]
    fn brandable_caps_are_respected() {
        let candidates = Generator::default().generate();
        for (len, cap) in DEFAULT_BRANDABLE_CAPS.iter().enumerate().skip(2) {
            let count = candidates
                .iter()
                .filter(|c| c.category == Category::Brandable && c.username.len() == len)
                .count();
            assert!(count <= *cap, "length {len} has {count} brandables");
            assert!(count > 0, "length {len} has no brandables");
        }
    }

    #[test]
    fn generated_patterns_are_pronounceable_and_scored() {
        for name in brandable_patterns() {
            if is_blocked(&name) {
                continue;
            }
            let len = name.len();
            let score = ranking::score(&name, Category::Brandable).total();
            if score >= MIN_BRANDABLE_SCORE[len] {
                assert!(
                    ranking::is_pronounceable(&name),
                    "high-scoring pattern {name} should be pronounceable"
                );
            }
        }
    }

    #[test]
    fn pattern_pool_has_the_expected_size() {
        let count = brandable_patterns().len();
        assert!(
            (30_000..45_000).contains(&count),
            "unexpected pattern count: {count}"
        );
    }

    #[test]
    fn classify_covers_every_category() {
        assert_eq!(classify("q"), Category::Letter);
        assert_eq!(classify("7"), Category::Digit);
        assert_eq!(classify("$"), Category::Symbol);
        assert_eq!(classify("API"), Category::Initialism);
        assert_eq!(classify("wolf"), Category::Word);
        assert_eq!(classify("au"), Category::Element);
        assert_eq!(classify("jp"), Category::Country);
        assert_eq!(classify("4u"), Category::Alphanumeric);
        assert_eq!(classify("zylo"), Category::Brandable);
        assert_eq!(classify("zylophone"), Category::Brandable);
    }

    #[test]
    fn blocklist_wins_over_everything() {
        assert!(is_blocked("FUCK"));
        assert!(is_blocked("ass"));
        assert!(!is_blocked("bass"));
        assert!(!is_blocked("ox"));
        assert!(!vocab().words.iter().any(|word| is_blocked(word)));
        assert!(!vocab().initialisms.iter().any(|word| is_blocked(word)));
    }

    #[test]
    fn vocabulary_lists_are_well_formed() {
        let lists: [(&str, &str, usize, usize); 9] = [
            ("WORDS_2", WORDS_2, 2, 2),
            ("WORDS_3", WORDS_3, 3, 3),
            ("WORDS_4", WORDS_4, 4, 4),
            ("INTL_2", INTL_2, 2, 2),
            ("INTL_3", INTL_3, 3, 3),
            ("INTL_4", INTL_4, 4, 4),
            ("INITIALISMS", INITIALISMS, 2, 4),
            ("ELEMENTS", ELEMENTS, 2, 2),
            ("COUNTRIES", COUNTRIES, 2, 2),
        ];
        for (label, text, min, max) in lists {
            let mut seen = BTreeSet::new();
            for word in text.split_whitespace() {
                assert!(is_valid_shape(word), "{label}: invalid entry {word:?}");
                assert!(
                    (min..=max).contains(&word.len()),
                    "{label}: entry {word:?} has the wrong length"
                );
                assert!(seen.insert(word), "{label}: duplicate entry {word:?}");
            }
            assert!(seen.len() > 20, "{label}: list looks too small");
        }
        for word in ALPHANUMERICS.split_whitespace() {
            assert!(
                is_valid_shape(word) && word.bytes().any(|b| b.is_ascii_digit()),
                "bad alphanumeric {word:?}"
            );
        }
    }

    #[test]
    fn invalid_length_ranges_are_rejected() {
        assert!(GeneratorConfig::default().validate().is_ok());
        assert!(GeneratorConfig {
            min_len: 0,
            ..GeneratorConfig::default()
        }
        .validate()
        .is_err());
        assert!(GeneratorConfig {
            max_len: 5,
            ..GeneratorConfig::default()
        }
        .validate()
        .is_err());
        assert!(GeneratorConfig {
            min_len: 3,
            max_len: 2,
            ..GeneratorConfig::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn singles_cover_letters_digits_and_symbols() {
        let names = singles();
        assert_eq!(names.len(), 26 + 10 + ALLOWED_SYMBOLS.len());
        assert!(
            names.contains(&"a")
                && names.contains(&"z")
                && names.contains(&"0")
                && names.contains(&"$")
        );
    }
}
