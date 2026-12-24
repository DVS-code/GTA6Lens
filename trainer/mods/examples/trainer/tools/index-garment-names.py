"""Index readable names for wardrobe items without an in-game name.

Reads src/openvi-wardrobe.bin and src/openvi-strings.bin (from index-openvi.mjs) and writes
src/garment_tables.rs: the garment type of every mesh name the wardrobe uses, the category names
recovered from category hashes (matched by hashing candidate names), and ancestry codes.
Run from anywhere: python3 tools/index-garment-names.py
"""
import collections
import struct
from pathlib import Path

SRC = Path(__file__).resolve().parent.parent / "src"


import re

# Mesh-name prefix -> (noun, kind). kind 'pre': style goes before the noun ("Casual Cap");
# 'self': the style word is the garment ("Sneakers" from shoes+sneakers).
PREFIX = [
 ('beltattachment','Belt Attachment','pre'),('beltbuckles','Belt Buckle','pre'),('bagstrap','Bag Strap','pre'),
 ('basebottoms','Base Layer Bottoms','pre'),('basetops','Base Layer Top','pre'),
 ('bodypiercings','Body Piercing','pre'),('bodychains','Body Chain','pre'),('bodyhair','Body Hair','pre'),('bodysuit','Bodysuit','pre'),
 ('bodice','Bodice','self'),('bandana','Bandana','pre'),('badge','Badge','pre'),('backpack','Backpack','pre'),
 ('beard','Beard','pre'),('boots','Boots','pre'),('bracelet','Bracelet','pre'),('bra','Bra','pre'),('brows','Brows','pre'),
 ('coat','Coat','pre'),('costume','Costume','pre'),('chesthair','Chest Hair','pre'),('armpithair','Armpit Hair','pre'),('leghair','Leg Hair','pre'),('genitalhair','Pubic Hair','pre'),
 ('dress','Dress','pre'),('eyecaps','Eye Caps','pre'),('fingernails','Fingernails','pre'),('toenails','Toenails','pre'),
 ('fullbody','Outfit','pre'),('fitted','Fitted','pre'),('gilet','Vest','pre'),('gloves','Gloves','pre'),('goggles','Goggles','pre'),
 ('hairaccs','Hair Accessory','pre'),('hair','Hair','pre'),('hatcap','Cap','pre'),('hat','Hat','pre'),('headphones','Headphones','pre'),('helmet','Helmet','pre'),
 ('holsters','Holster','pre'),('hoodie','Hoodie','pre'),('jacket','Jacket','pre'),('lashes','Lashes','pre'),('lights','Light','pre'),
 ('lingerie','Lingerie','pre'),('masks','Mask','pre'),('medical','Medical','pre'),('mustache','Mustache','pre'),
 ('necklace','Necklace','pre'),('neckwear','Neckwear','pre'),('pants','Pants','pre'),('patch','Patch','pre'),
 ('piercinginvearlobes','Earlobe Piercing','pre'),('piercinginvearlobe','Earlobe Piercing','pre'),('piercings','Piercing','pre'),
 ('rings','Rings','pre'),('shades','Sunglasses','pre'),('shirt','Shirt','pre'),('shoes','Shoes','pre'),('shorts','Shorts','pre'),
 ('skirt','Skirt','pre'),('socks','Socks','pre'),('specs','Glasses','pre'),('specialcase','Special Case','pre'),('suspenders','Suspenders','pre'),
 ('sweatshirt','Sweatshirt','pre'),('swimsuit','Swimsuit','pre'),('tagname','Name Tag','self'),('tanktop','Tank Top','pre'),('tape','Tape','pre'),
 ('teethaccs','Teeth Accessory','pre'),('teeth','Teeth','pre'),('towel','Towel','pre'),('tshirt','T-Shirt','pre'),('undies','Underwear','pre'),
 ('vest','Vest','pre'),('watch','Watch','pre'),('wigs','Wig','pre'),('wrap','Wrap','pre'),('anklets','Anklet','pre'),('apron','Apron','pre'),
 ('armortorso','Body Armor','pre'),('armorarm','Arm Armor','pre'),('armorleg','Leg Armor','pre'),('armorloadout','Loadout','pre'),
 ('legacyped','Legacy Outfit','pre'),('legacyhead','Legacy Head','pre'),
]

# Whole compounds with their own wording.
WHOLE = {
 'shoessneakers':'Sneakers','shoescanvas':'Canvas Shoes','shoescourts':'Court Shoes','shoessandals':'Sandals','shoesflipflops':'Flip-Flops',
 'shoesloafers':'Loafers','shoesclogs':'Clogs','shoesbrogues':'Brogues','shoesoxford':'Oxfords','shoesboat':'Boat Shoes','shoesslippers':'Slippers',
 'shoesmoccasin':'Moccasins','shoesflippers':'Swim Fins','shoesderby':'Derby Shoes','shoesmonk':'Monk Shoes','shoescovers':'Shoe Covers',
 'pantsjeans':'Jeans','pantsleggings':'Leggings','pantschinos':'Chinos','pantscropped':'Cropped Pants','pantspyjama':'Pajama Pants','pantsscrubs':'Scrub Pants',
 'shortsjeans':'Denim Shorts','shortsswim':'Swim Shorts','shortsboard':'Board Shorts','shortshotpants':'Hot Pants','shortspajama':'Pajama Shorts',
 'tshirtcrewneck':'Crew-Neck T-Shirt','tshirtvneck':'V-Neck T-Shirt','tshirtpolo':'Polo Shirt','tshirtcrop':'Crop Top','tshirtoffshoulder':'Off-Shoulder Top',
 'tshirtraglan':'Raglan T-Shirt','tshirthenley':'Henley','tshirtscoop':'Scoop-Neck T-Shirt','tshirtscrubs':'Scrub Top','tshirtsports':'Sports T-Shirt',
 'sweatshirtcrewneck':'Crew-Neck Sweatshirt','sweatshirtvneck':'V-Neck Sweatshirt','sweatshirtturtleneck':'Turtleneck','sweatshirtzipneck':'Zip-Neck Sweatshirt',
 'shirtcuban':'Cuban Shirt','shirtdress':'Dress Shirt','shirtblouse':'Blouse','shirtcrop':'Cropped Shirt','shirtduty':'Duty Shirt',
 'hoodiezip':'Zip Hoodie','hoodiepullover':'Pullover Hoodie','tanktopcropped':'Cropped Tank Top',
 'hatcapcasual':'Casual Cap','hatcaparmy':'Army Cap','hatbucket':'Bucket Hat','hatbeanie':'Beanie','hatvisor':'Visor','hatcowboy':'Cowboy Hat',
 'hatfedora':'Fedora','hatflatcap':'Flat Cap','hatsun':'Sun Hat','hatboater':'Boater','hattophat':'Top Hat','hatcampaign':'Campaign Hat','hatuniform':'Uniform Cap',
 'shadeswrap':'Wrap Sunglasses','shadessquare':'Square Sunglasses','shadescateye':'Cat-Eye Sunglasses','shadesaviators':'Aviator Sunglasses',
 'shadesrectangle':'Rectangle Sunglasses','shadesround':'Round Sunglasses','shadesbutterfly':'Butterfly Sunglasses','shadesshield':'Shield Sunglasses',
 'shadessports':'Sports Sunglasses','shadessafety':'Safety Sunglasses','shadesnovelty':'Novelty Sunglasses',
 'specssquare':'Square Glasses','specsrectangle':'Rectangle Glasses','specsround':'Round Glasses','specsbutterfly':'Butterfly Glasses',
 'specsaviators':'Aviator Glasses','specssafety':'Safety Glasses','specscateye':'Cat-Eye Glasses',
 'wrapbandana':'Bandana Face Wrap','wrapneckgaiter':'Neck Gaiter','wrapbalaclava':'Balaclava','wraphood':'Hood','wrapscuba':'Scuba Hood',
 'bandanaheadband':'Headband','bandanapirate':'Pirate Bandana','brabikini':'Bikini Top','brastrapless':'Strapless Bra','bratriangle':'Triangle Bra',
 'brabalcony':'Balcony Bra','brabondage':'Bondage Bra','brafullcup':'Full-Cup Bra','brasports':'Sports Bra',
 'undiesswimming':'Swim Briefs','undiesgstring':'G-String','undiesboxers':'Boxers','undiesthong':'Thong','undiesbriefs':'Briefs','undiesjammers':'Jammers',
 'undiestanga':'Tanga','undieshipshorts':'Hip Shorts','necklacependant':'Pendant Necklace','necklacemulti':'Layered Necklaces','necklacechain':'Chain Necklace',
 'necklacebead':'Bead Necklace','necklaceriviere':'Rivière Necklace','necklacefestoon':'Festoon Necklace','necklacewoven':'Woven Necklace','necklacechoker':'Choker',
 'ringsassort':'Assorted Rings','ringsmulti':'Multiple Rings','ringssignet':'Signet Ring','ringsice':'Iced-Out Rings','ringsbiker':'Biker Rings',
 'braceletbangle':'Bangle','braceletchain':'Chain Bracelet','braceletbeaded':'Beaded Bracelet','braceletdisposable':'Wristband','braceletwoven':'Woven Bracelet',
 'braceletdiamond':'Diamond Bracelet','braceletmulti':'Stacked Bracelets','braceletprison':'Prison Wristband',
 'piercingsmulti':'Multiple Piercings','piercingshoop':'Hoop Piercing','piercingsstud':'Stud Piercing','piercingsdrop':'Drop Earrings','piercingsdangle':'Dangle Earrings',
 'piercingsclimbers':'Ear Climbers','piercinginvearlobeshoop':'Earlobe Hoops','piercinginvearlobesmulti':'Earlobe Piercings','piercinginvearlobesstud':'Earlobe Studs',
 'watchcrowex':'Crowex Watch','watchblancgiroux':'Blanc Giroux Watch','watchmedici':'Medici Watch','watchnovak':'Novak Watch','watchsmart':'Smartwatch',
 'watchsports':'Sports Watch','watchdress':'Dress Watch','watchcasual':'Casual Watch',
 'jacketsuit':'Suit Jacket','jacketdenim':'Denim Jacket','jackettrack':'Track Jacket','jacketblazer':'Blazer','jacketbomber':'Bomber Jacket',
 'jacketcardigan':'Cardigan','jacketbiker':'Biker Jacket','jacketblouson':'Blouson','jacketharrington':'Harrington Jacket','jacketbaseball':'Baseball Jacket',
 'jacketrobe':'Robe','jacketracer':'Racer Jacket','jacketshacket':'Shirt Jacket','jacketcoaching':'Coach Jacket','jacketchore':'Chore Jacket',
 'jacketfur':'Fur Coat','jacketfield':'Field Jacket',
 'dresssun':'Sundress','dressmini':'Mini Dress','dressjumpsuit':'Jumpsuit','dresswrap':'Wrap Dress','dresscocktail':'Cocktail Dress','dresstunic':'Tunic',
 'dressplaysuit':'Playsuit','dressblouson':'Blouson Dress','dresshospital':'Hospital Gown','dresstank':'Tank Dress','dressuniform':'Uniform Dress','dressnightgown':'Nightgown',
 'skirtpencil':'Pencil Skirt','skirttube':'Tube Skirt','skirtboho':'Boho Skirt',
 'swimsuitsport':'Sports Swimsuit','swimsuithalter':'Halter Swimsuit','swimsuitplunge':'Plunge Swimsuit','swimsuitlongsleeve':'Long-Sleeve Swimsuit','swimsuittankini':'Tankini',
 'fullbodyboilersuit':'Boiler Suit','fullbodyoveralls':'Overalls','fullbodysport':'Sports Bodysuit','fullbodyromper':'Romper','fullbodybodysuit':'Bodysuit',
 'fullbodyscuba':'Wetsuit','fullbodyflightsuit':'Flight Suit','bodicecorset':'Corset','bodicebustier':'Bustier','lingeriebodysuit':'Lingerie Bodysuit','lingerieteddy':'Teddy',
 'gilethivis':'Hi-Vis Vest','giletlifevest':'Life Vest','giletbiker':'Biker Vest','giletcasual':'Casual Vest','giletpadded':'Padded Vest','gilettactical':'Tactical Vest',
 'vestnolapel':'Waistcoat','apronbib':'Bib Apron','apronwaist':'Waist Apron','coatturnout':'Turnout Coat','coatmedical':'Lab Coat','pantsturnout':'Turnout Pants',
 'neckweartie':'Tie','neckwearbowtie':'Bow Tie','neckwearsailortie':'Sailor Tie','neckwearstethoscope':'Stethoscope','neckwearcravat':'Cravat','neckwearpussybow':'Pussy-Bow',
 'helmetmotor':'Motorcycle Helmet','helmettactical':'Tactical Helmet','helmetcycle':'Bicycle Helmet','helmetsafety':'Hard Hat','helmetfirefighter':'Firefighter Helmet',
 'headphonesover':'Over-Ear Headphones','headphonesinner':'Earbuds','masksnovelty':'Novelty Mask','masksdiving':'Diving Mask','maskstactical':'Tactical Mask',
 'masksmasquerade':'Masquerade Mask','maskssurgical':'Surgical Mask','masksdust':'Dust Mask','masksrespirator':'Respirator',
 'gogglessports':'Sports Goggles','gogglessafety':'Safety Goggles','gogglestactical':'Tactical Goggles',
 'glovessports':'Sports Gloves','gloveswork':'Work Gloves','glovescasual':'Casual Gloves','glovestactical':'Tactical Gloves','glovesdisposable':'Disposable Gloves',
 'gloveschemical':'Chemical Gloves','glovesnovelty':'Novelty Gloves','glovesheatresistant':'Heat-Resistant Gloves','gloveswrap':'Hand Wraps',
 'bootswork':'Work Boots','bootslogger':'Logger Boots','bootstactical':'Tactical Boots','bootskneehigh':'Knee-High Boots','bootsankle':'Ankle Boots',
 'bootsmotorcross':'Motocross Boots','bootshiking':'Hiking Boots','bootscombat':'Combat Boots','bootscowboy':'Cowboy Boots','bootscasual':'Casual Boots',
 'bootslong':'Tall Boots','bootsbiker':'Biker Boots','bootsriding':'Riding Boots','bootswinter':'Winter Boots','bootschelsea':'Chelsea Boots','bootsnovelty':'Novelty Boots',
 'sockssports':'Sports Socks','teethaccsgrills':'Grill','teethmodular':'Teeth','towelneck':'Neck Towel','towelshower':'Bath Towel','tapepasties':'Pasties',
 'fittedshowercap':'Shower Cap','medicaldressing':'Bandage','lightssports':'Head Torch','suspendersclip':'Suspenders','backpacktank':'Air Tank',
 'armortorsoswat':'SWAT Body Armor','armortorsomilitary':'Military Body Armor','armortorsolaw':'Police Body Armor','armortorsomotorcross':'Motocross Chest Protector',
 'armortorsobase':'Body Armor','armorarmswat':'SWAT Arm Armor','armorlegswat':'SWAT Leg Armor','armorloadoutswat':'SWAT Loadout',
 'badgepolicegeneric':'Police Badge','badgepoliceofficer':'Police Officer Badge','badgehighwaypatrolsheriff':'Highway Patrol Badge',
 'holstersshoulderpolice':'Police Shoulder Holster','holstersshouldertactical':'Tactical Shoulder Holster','holsterslegtactical':'Tactical Leg Holster',
 'holsterslegutility':'Utility Leg Holster','holsterswaistpolice':'Police Belt Holster','patchswatgeneric':'SWAT Patch',
 'beltattachmentmilitary':'Military Belt','beltattachmentfannypack':'Fanny Pack','beltattachmentpolice':'Police Duty Belt','beltattachmentconstruction':'Tool Belt',
 'beltattachmentoutdoors':'Outdoor Belt','beltattachmentharness':'Harness','beltattachmentnovelty':'Novelty Belt','beltbucklesplate':'Plate Belt Buckle','beltbucklesframe':'Frame Belt Buckle',
 'beardgoatee':'Goatee','beardfull':'Full Beard','beardbox':'Boxed Beard','beardstache':'Mustache','beardstubble':'Stubble','bearddutch':'Dutch Beard',
 'beardbandholz':'Bandholz Beard','beardbraided':'Braided Beard','beardchops':'Mutton Chops','beardpencil':'Pencil Mustache','beardimperial':'Imperial Beard',
 'beardstrip':'Chin Strip','beardvandyke':'Van Dyke','mustachechevron':'Chevron Mustache',
 'hairlob':'Lob','hairponytail':'Ponytail','hairbun':'Bun','hairbob':'Bob','hairflow':'Flow','hairdreadlocks':'Dreadlocks','hairtopknot':'Top Knot',
 'hairmullet':'Mullet','hairpixie':'Pixie Cut','hairafro':'Afro','hairquiff':'Quiff','haircaesar':'Caesar Cut','haircornrows':'Cornrows','hairbuzzcut':'Buzz Cut',
 'hairdutchbraid':'Dutch Braids','hairreceding':'Receding Hairline','hairpompadour':'Pompadour','haircrew':'Crew Cut','hairhalfbun':'Half Bun','hairfohawk':'Faux Hawk',
 'hairspiky':'Spiky Hair','haireartuck':'Ear-Tuck Hair','hairpigtails':'Pigtails','haircombover':'Comb-Over','haircurtains':'Curtains','hairafropuff':'Afro Puffs',
 'hairboxbraid':'Box Braids','hairfrenchbraid':'French Braid','hairhightop':'High-Top Fade','hairmohawk':'Mohawk','hairfingerwave':'Finger Waves','hairknot':'Knot',
 'hairbouffant':'Bouffant','hairaccsband':'Hair Band','wigsbob':'Bob Wig','browsflat':'Flat Brows','browsround':'Round Brows','browsangle':'Angled Brows',
 'lashesnatural':'Natural Lashes','lashesdoll':'Doll Lashes','lashesopen':'Open Lashes','lashescat':'Cat Lashes',
 'fingernailsnatural':'Natural Nails','fingernailsbeauty':'Manicured Nails','toenailsnatural':'Natural Toenails',
 'bodyhairfull':'Body Hair','leghairfull':'Leg Hair','armpithairfull':'Armpit Hair','chesthairfull':'Chest Hair','genitalhairfull':'Pubic Hair','bodyhairgenitals':'Pubic Hair',
 'bodypiercingsmulti':'Body Piercings','bodychainsjeweled':'Jeweled Body Chain','bodysuitbaby':'Onesie','bodysuitsport':'Sports Bodysuit',
 'ankletschain':'Chain Anklet','ankletsweights':'Ankle Weights','ankletsprison':'Ankle Monitor','bagstrapbackpack':'Backpack Straps',
 'costumeanimal':'Animal Costume','costumebondage':'Bondage Outfit','tagname':'Name Tag','eyecapsgeneric':'Eye Caps','specialcasegeneric':'Case',
 'scextrahiddenpoly':'', 'legacypedworld':'Legacy Outfit','legacypedcs':'Legacy Outfit','legacyheadcs':'Legacy Head',
 'hand':'Hands','feet':'Feet','head':'Head','sceyes':'Eyes','schelmetgeneric':'Helmet','schelmetdemon':'Demon Helmet','scupperaccsgeneric':'Upper Accessory',
 'scupperaccsdemon':'Demon Accessory','scloweraccsdemon':'Demon Lower Accessory','schornsdemon':'Demon Horns','bodylowergen':'Lower Body','bodyuppergen':'Upper Body',
}
STYLE = {'casual':'Casual','sports':'Sports','tactical':'Tactical','work':'Work','cargo':'Cargo','track':'Track','dress':'Dress','duty':'Duty','swim':'Swim',
 'chinos':'Chino','novelty':'Novelty','generic':'','military':'Military','police':'Police','cropped':'Cropped','sport':'Sports','biker':'Biker'}

def split_style(rest):
    return STYLE.get(rest, rest.title())

def type_name(head):
    if head in WHOLE: return WHOLE[head]
    for p,noun,kind in sorted(PREFIX,key=lambda x:-len(x[0])):
        if head.startswith(p):
            rest=head[len(p):]
            if not rest: return noun
            s=split_style(rest)
            return (s+' '+noun).strip() if kind=='pre' else noun
    return None

BODY=re.compile(r'^(?P<owner>.*?)(?:^|_)(?P<head>[a-z0-9]+)_(?P<body>(?:f|m)[a-z]{0,2}\d)_(?:(?P<eth>[a-z]{3,4})_)?(?P<index>\d{3})(?:_|$)')
OWNER_SKIP={'player_story000_00','player_story000_01','s01','hc','sc',''}
def parse(mesh):
    m=BODY.match(mesh)
    if not m: return None
    return m.group('owner'), m.group('head'), m.group('body'), m.group('eth'), int(m.group('index'))
WHOLE.update({'piercing':'Piercing','slingsmedical':'Arm Sling','camerahelmet':'Helmet Camera','legacyhaircs':'Legacy Hair','chopsmutton':'Mutton Chops',
 'scuppergarmentdemon':'Demon Garment','piercinginvupearrtbar':'Upper Ear Bar','bodylowercau':'Lower Body','bodyuppercau':'Upper Body',
 'stubbleregular':'Stubble','pinsmilitary':'Military Pins','piercinginvliphoop':'Lip Hoop','piercinginvbrowrthoop':'Brow Hoop','scmouth':'Mouth',
 'piercinginvnosestud':'Nose Stud','pinsbadge':'Badge Pin','earrings':'Earrings'})
ETH={'lat':'Latin','cau':'Caucasian','afr':'African','asi':'Asian','nat':'Native','gen':'Generic','base':'Base','mid':'Middle Eastern','ind':'Indian','pac':'Pacific'}

# Cracked category hashes: name in the game's data -> (display, group).
SECTIONS = {'complexion': 'Skin & complexion', 'roughness': 'Skin & complexion', 'skin': 'Skin & complexion',
            'skintone': 'Skin & complexion', 'teeth': 'Teeth', 'makeup': 'Makeup', 'holsters': 'Holsters',
            'bodypiercings': 'Piercings', 'tattoo': 'Face tattoos', 'dirtapron': 'Blood & dirt', 'bodyshape': 'Arms & shoulders'}


def cat_section(name):
    for prefix, section in SECTIONS.items():
        if name.startswith(prefix):
            return section
    return 'Injuries'


def cat_display(name):
    if name.startswith('bodyshape'):
        return ({'bodyshapetricepvolume': 'Tricep Volume', 'bodyshapebicepvolume': 'Bicep Volume'}[name], 10)
    p=name.split('_')
    zone=lambda z:{'head':'Head','body':'Body','legs':'Legs','teeth':'Teeth'}.get(z,z.title())
    COMPLEXION={'stretchmarks':'Stretch Marks','blemish':'Blemishes','cellulite':'Cellulite','detail':'Skin Detail','bodyhair':'Body Hair Shadow',
        'red':'Redness','acne':'Acne','leather':'Weathered Skin','eczema':'Eczema','tired':'Tired Look','blush':'Flushed Cheeks'}
    if p[0]=='complexion': return (f"{COMPLEXION[p[1]]} ({zone(p[2])})",10)
    if p[0]=='roughness': return (f"{'Oily Skin' if p[1]=='oil' else 'Lotion Sheen'} ({zone(p[2])})",10)
    if p[0]=='skin' and p[1]=='doll': return (f"Smooth Skin ({zone(p[2])})",10)
    if p[0]=='teeth': return ({'filth':'Dirty Teeth','cavity':'Cavities','stain':'Stained Teeth'}[p[1]],1)
    EFF={'scars':'Scars','bruise':'Bruises','blood':'Blood','cuts':'Cuts','damage':'Damage','combo':'Wounds','cocaine':'Cocaine Residue','accident':'Crash Injuries'}
    if p[0] in EFF and len(p)==2: return (f"{EFF[p[0]]} ({zone(p[1])})",9)
    SINGLE={'skintone':('Skin Tone',10),'makeupbrows':('Brow Makeup',1),'makeuplashes':('Lash Makeup',1),'makeupbodyglitter':('Body Glitter',1),
        'makeuplashescolor':('Lash Colour',1),'holsterswaist':('Waist Holsters',6),'holstersshoulder':('Shoulder Holsters',6),'bodypiercings':('Body Piercings',6),
        'tattooface':('Face Tattoos',7),'tattooforehead':('Forehead Tattoos',7),'tattoofacefull':('Full Face Tattoos',7),'tattoofacechin':('Chin Tattoos',7),
        'tattoofacemustache':('Mustache Tattoos',7),'tattoofaceforehead':('Forehead Tattoos',7),'dirtapron':('Apron Dirt',9)}
    return SINGLE[name]
WHOLE.update({'armorarmmotorcross':'Motocross Arm Guards','armorlegfootball':'Football Leg Pads','armorlegmotorcross':'Motocross Knee Guards',
 'basebottomstights':'Tights','basetopstights':'Tights Top','basebottomssports':'Sports Base Layer','basetopscrew':'Crew-Neck Base Layer',
 'basetopssports':'Sports Base Layer Top','beardsoulpatch':'Soul Patch','bodyhairarmpits':'Armpit Hair','coatrain':'Raincoat','coattrench':'Trench Coat',
 'costumetail':'Costume Tail','fittedheadlamp':'Headlamp','hairaccessoriescuff':'Hair Cuff','hairflattop':'Flat Top','hairheadbandbraid':'Headband Braid',
 'patchpolicegeneric':'Police Patch','teethgaps':'Gap Teeth','vestshawlcollar':'Shawl-Collar Waistcoat','skirtcustom':'Skirt','beardducktail':'Ducktail Beard',
 'ankletscuff':'Cuff Anklet','ankletsdiamond':'Diamond Anklet','gogglestech':'Tech Goggles','pantswingsuit':'Wingsuit','wigslob':'Lob Wig',
 'fingernailscostume':'Costume Nails','toenailscostume':'Costume Toenails'})

# Category hashes recovered by hashing candidate names (joaat) against the hashes the wardrobe
# tables leave unnamed. Only names whose pattern repeats (several body zones) or that are plain
# words are kept.
CRACKED = """
0884972e complexion_stretchmarks_legs
0efe3892 roughness_oil_head
1110ac76 roughness_lotion_head
1695a1de complexion_blemish_body
1cf747ac skin_doll_legs
1f2d2638 complexion_cellulite_legs
2cba01f1 complexion_detail_body
3a77752e roughness_lotion_body
3c99daca scars_legs
3d3727b6 complexion_blemish_legs
40d9264a bruise_body
4123fd21 complexion_bodyhair_body
44d4f837 complexion_red_head
475e41c6 cuts_head
4dd613cd complexion_acne_body
4df80f3a scars_head
4e548605 blood_legs
4e9e55e1 skin_doll_body
522444fa complexion_red_body
53d0b032 teeth_filth_teeth
572e89a9 damage_head
574aa143 complexion_leather_body
5a43596f teeth_cavity_teeth
63f212bb complexion_bodyhair_legs
6826bc28 complexion_eczema_body
7a01f5dc complexion_eczema_head
8faf94b4 scars_body
912221a2 complexion_stretchmarks_body
953e5dcb roughness_oil_legs
98bf53e5 complexion_acne_head
9a4ddbba bruise_head
a4423cf4 bruise_legs
ac71c6a9 complexion_red_legs
b4fb53eb complexion_tired_head
bda9f5ab complexion_leather_legs
be913665 complexion_eczema_legs
c22df922 skin_doll_head
c23fb388 roughness_oil_body
c7506621 teeth_stain_teeth
d9388077 complexion_blemish_head
ee1f086f roughness_lotion_legs
f16cc6d9 complexion_leather_head
f43d8a9d complexion_blush_head
fb5163a4 blood_body
42c0027a combo_body
57c41ede combo_head
42fc0227 cocaine_body
fb276a6d cocaine_head
685a0300 accident_head
d6852e52 accident_legs
ff8a872c accident_body
2b7f9bc8 skintone
0242a48f makeupbrows
637bc818 makeuplashes
0befaaf4 holsterswaist
9bd332fb holstersshoulder
800930d2 bodypiercings
61cbf41f tattooface
f97fa983 tattooforehead
a7557df9 makeupbodyglitter
b451c220 makeuplashescolor
5c61768f dirtapron
419601b4 tattoofaceforehead
9d7fc81c tattoofacefull
d9bebef6 tattoofacechin
9b5a9421 tattoofacemustache
1a1d2a69 bodyshapetricepvolume
3cb669d0 bodyshapebicepvolume
"""


def joaat(text):
    h = 0
    for b in text.lower().encode():
        h = (h + b) & 0xFFFFFFFF
        h = (h + (h << 10)) & 0xFFFFFFFF
        h ^= h >> 6
    h = (h + (h << 3)) & 0xFFFFFFFF
    h ^= h >> 11
    return (h + (h << 15)) & 0xFFFFFFFF


def meshes():
    strings = (SRC / "openvi-strings.bin").read_bytes()
    wardrobe = (SRC / "openvi-wardrobe.bin").read_bytes()
    for at in range(0, len(wardrobe), 40):
        offset = struct.unpack_from("<I", wardrobe, at + 12)[0]
        yield strings[offset:strings.index(b"\0", offset)].decode()


def main():
    heads = {p[1] for p in map(parse, filter(None, meshes())) if p}
    missing = sorted(h for h in heads if type_name(h) is None)
    if missing:
        raise SystemExit("name these mesh types in WHOLE: " + ", ".join(missing))
    types = sorted((h, type_name(h)) for h in heads)
    cracked = [line.split() for line in CRACKED.strip().splitlines()]
    for hash_text, name in cracked:
        assert joaat(name) == int(hash_text, 16), name
    cats = sorted({int(h, 16): (*cat_display(n), cat_section(n)) for h, n in cracked}.items())
    out = ["//! Readable names for wardrobe items the game gives no display name: from the item's own",
           "//! mesh name (`hatcapcasual_fr1_006_...` is the seventh casual cap) and from category names",
           "//! recovered from the game's category hashes. Generated by tools/index-garment-names.py.", "",
           "/// Mesh-name garment types, sorted: the type word in the mesh name and the name to show.",
           f"pub const TYPES: [(&str, &str); {len(types)}] = ["]
    out += [f'    ("{h}", "{n}"),' for h, n in types]
    out += ["];", "",
            "/// Categories the wardrobe tables don't name, by hash (recovered from the game's names): item",
            "/// name, group, section.",
            f"pub const CATEGORIES: [(u32, &str, u8, &str); {len(cats)}] = ["]
    out += [f'    (0x{h:08X}, "{n}", {g}, "{sec}"),' for h, (n, g, sec) in cats]
    out += ["];", "", "/// Head and eye mesh ancestry codes, sorted.", f"pub const ANCESTRY: [(&str, &str); {len(ETH)}] = ["]
    out += [f'    ("{k}", "{v}"),' for k, v in sorted(ETH.items())]
    out += ["];"]
    (SRC / "garment_tables.rs").write_text("\n".join(out) + "\n")
    print(f"Indexed {len(types)} garment types and {len(cats)} category names")


if __name__ == "__main__":
    main()
