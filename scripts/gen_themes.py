# Generates web/src/themes.css and web/src/themes.ts from one palette table.
import json, sys
out_dir = sys.argv[1]

# id, name, kind, note, palette. Keys: bg bg1 bg2 bg3 line line2 fg fg2 fg3 accent accent2 onaccent ok warn err claude codex (surface defaults to bg1 for dark)
T = [
 ('daylight', 'Daylight', 'light', 'White and cream, like the logo.', None),
 ('paper-sand', 'Paper Sand', 'light', 'Warm cream paper, ink-blue text.', dict(
   bg='#fdf6e3', bg1='#fbf2da', bg2='#f4ecd4', bg3='#ebe3cb', line='#e4dcc3', line2='#d6cdb2', surface='#fffbef',
   fg='#073642', fg2='#2f4c55', fg3='#4a6168', accent='#1f6fb2', accent2='#185b93', onaccent='#ffffff',
   ok='#3e7a10', warn='#8a5a00', err='#bd3a2e', claude='#b5532f', codex='#0d7d61', reply='#0b3a46')),
 ('graphite-night', 'Graphite Night', 'dark', 'Neutral charcoal, today\'s blue accent.', dict(
   bg='#121315', bg1='#17181b', bg2='#0e0f11', bg3='#25262b', line='#2a2b30', line2='#3a3b41',
   fg='#ececea', fg2='#bdbdb7', fg3='#a2a29c', accent='#7b9cff', accent2='#98b2ff', onaccent='#0b1430',
   ok='#5ccb93', warn='#e5ad4a', err='#f4847a', claude='#e5926f', codex='#3fc9a0')),
 ('midnight-ink', 'Midnight Ink', 'dark', 'Deep blue-black, calm and cool.', dict(
   bg='#0b1120', bg1='#101829', bg2='#090e1a', bg3='#1b2438', line='#1f2a40', line2='#2e3b55',
   fg='#e7ecf6', fg2='#b0bbd0', fg3='#97a4bb', accent='#86a8ff', accent2='#a3bdff', onaccent='#0a1430',
   ok='#62d29b', warn='#ecb553', err='#f78c82', claude='#e99a78', codex='#45cfa6')),
 ('dim-slate', 'Dim Slate', 'dark', 'Soft mid-grey, low glare for long sessions.', dict(
   bg='#24272e', bg1='#292c34', bg2='#1f2227', bg3='#353943', line='#383c46', line2='#4a4f5b',
   fg='#e6e7ea', fg2='#c0c3ca', fg3='#abafb7', accent='#8eaeff', accent2='#a9c1ff', onaccent='#101a38',
   ok='#6fd3a0', warn='#eeba5c', err='#f89287', claude='#eb9f7e', codex='#55d3ae')),
 ('true-black', 'True Black', 'dark', 'Pure black with hairlines; best on OLED.', dict(
   bg='#000000', bg1='#0a0a0a', bg2='#000000', bg3='#171717', line='#1f1f1f', line2='#2e2e2e',
   fg='#f5f5f3', fg2='#c2c2bd', fg3='#a4a49f', accent='#6f97ff', accent2='#8fadff', onaccent='#050b1f',
   ok='#57c98f', warn='#e3a944', err='#f47c71', claude='#e38c69', codex='#3cc79e')),
 ('vampire-velvet', 'Vampire Velvet', 'dark', 'Purple night with candy-bright accents.', dict(
   bg='#282a36', bg1='#2c2e3b', bg2='#21222c', bg3='#383a4a', line='#343746', line2='#44475a',
   fg='#f8f8f2', fg2='#d0d1e0', fg3='#b5b7cf', accent='#bd93f9', accent2='#cfaefb', onaccent='#1c1d26',
   ok='#50fa7b', warn='#ffb86c', err='#ff6e6e', claude='#ffa07a', codex='#8be9fd')),
 ('harbor-night', 'Harbor Night', 'dark', 'Blue-grey editor classic, soft sky accent.', dict(
   bg='#282c34', bg1='#2c313a', bg2='#21252b', bg3='#3a3f4b', line='#353b45', line2='#454b57',
   fg='#e6e9ef', fg2='#c0c6d1', fg3='#a9b1be', accent='#61afef', accent2='#83c1f3', onaccent='#1b1f27',
   ok='#98c379', warn='#e5c07b', err='#e88690', claude='#e5a07b', codex='#56b6c2')),
 ('owl-watch', 'Owl Watch', 'dark', 'Deep ocean navy for late nights.', dict(
   bg='#011627', bg1='#04203a', bg2='#01111f', bg3='#0e2a45', line='#0f2a42', line2='#1d3b57',
   fg='#e2e9f2', fg2='#b7c5d6', fg3='#9baec4', accent='#82aaff', accent2='#a1bfff', onaccent='#011627',
   ok='#addb67', warn='#ecc48d', err='#f2777a', claude='#f78c6c', codex='#7fdbca')),
 ('ember-ink', 'Ember Ink', 'dark', 'Warm olive-black with electric highlights.', dict(
   bg='#272822', bg1='#2d2e27', bg2='#1e1f1c', bg3='#3b3c35', line='#37382f', line2='#49483e',
   fg='#f8f8f2', fg2='#cfcfc2', fg3='#b4b4a3', accent='#66d9ef', accent2='#8ae3f3', onaccent='#1e1f1c',
   ok='#a6e22e', warn='#e6db74', err='#ff6b91', claude='#fd971f', codex='#a6e22e')),
 ('fjord-frost', 'Fjord Frost', 'dark', 'Arctic blue-grey, frosty and quiet.', dict(
   bg='#2e3440', bg1='#333a47', bg2='#292e39', bg3='#3b4252', line='#3b4252', line2='#4c566a',
   fg='#eceff4', fg2='#d8dee9', fg3='#bac3d2', accent='#88c0d0', accent2='#a3d0dc', onaccent='#232831',
   ok='#a3be8c', warn='#ebcb8b', err='#e8939b', claude='#d9a27e', codex='#8fbcbb')),
 ('neon-metro', 'Neon Metro', 'dark', 'City-at-night indigo with neon blue.', dict(
   bg='#1a1b26', bg1='#1f2030', bg2='#16161e', bg3='#292e42', line='#24283b', line2='#343a55',
   fg='#c8d1f5', fg2='#a9b1d6', fg3='#979fc9', accent='#7aa2f7', accent2='#99b8f9', onaccent='#16161e',
   ok='#9ece6a', warn='#e0af68', err='#f7768e', claude='#ff9e64', codex='#73daca')),
 ('cocoa-lilac', 'Cocoa Lilac', 'dark', 'Soft pastel lilac on dark cocoa.', dict(
   bg='#1e1e2e', bg1='#232336', bg2='#181825', bg3='#313244', line='#2c2d40', line2='#45475a',
   fg='#cdd6f4', fg2='#bac2de', fg3='#a5acc7', accent='#cba6f7', accent2='#dbbff9', onaccent='#1e1e2e',
   ok='#a6e3a1', warn='#fab387', err='#f38ba8', claude='#fab387', codex='#94e2d5')),
 ('campfire', 'Campfire', 'dark', 'Retro warm browns with an ember orange.', dict(
   bg='#282828', bg1='#2e2c2a', bg2='#1d2021', bg3='#3c3836', line='#3c3836', line2='#504945',
   fg='#ebdbb2', fg2='#d5c4a1', fg3='#baaa91', accent='#fe8019', accent2='#fe9a4a', onaccent='#1d2021',
   ok='#b8bb26', warn='#fabd2f', err='#fb4934', claude='#fe8019', codex='#8ec07c')),
]

css = ['/* Generated from one palette table. "daylight" is :root in styles.css. */']
meta = []
for tid, name, kind, note, c in T:
    if c is None:
        meta.append(dict(id=tid, name=name, kind=kind, note=note, swatch=dict(bg='#ffffff', rail='#f7f3ea', card='#ffffff', line='#e8e2d6', fg='#121212', fg3='#5e5e58', accent='#17181c', ok='#1f7a4a', warn='#9a5b00', err='#b42318')))
        continue
    surface = c.get('surface', c['bg1'])
    mix = lambda col, pct: f'color-mix(in srgb, {col} {pct}%, {surface})'
    light = kind == 'light'
    v = {
      'bg': c['bg'], 'bg-1': c['bg1'], 'bg-2': c['bg2'], 'bg-3': c['bg3'], 'line': c['line'], 'line-2': c['line2'],
      'fg': c['fg'], 'fg-2': c['fg2'], 'fg-3': c['fg3'], 'accent': c['accent'], 'accent-2': c['accent2'],
      'accent-soft': mix(c['accent'], 12 if light else 18), 'accent-line': mix(c['accent'], 35 if light else 45),
      'claude': c['claude'], 'codex': c['codex'], 'jira': c['accent'] if not light else '#1868db', 'git': c['err'],
      'ok': c['ok'], 'warn': c['warn'], 'err': c['err'],
      'surface': surface, 'on-accent': c['onaccent'], 'on-fg': c['bg'],
      'ok-bg': mix(c['ok'], 12 if light else 16), 'ok-soft': mix(c['ok'], 8 if light else 11), 'ok-line': mix(c['ok'], 30 if light else 38),
      'warn-bg': mix(c['warn'], 12 if light else 16), 'warn-soft': mix(c['warn'], 8 if light else 11), 'warn-line': mix(c['warn'], 30 if light else 38),
      'err-bg': mix(c['err'], 12 if light else 16), 'err-soft': mix(c['err'], 8 if light else 11), 'err-line': mix(c['err'], 30 if light else 38),
      'claude-bg': mix(c['claude'], 12 if light else 16), 'codex-bg': mix(c['codex'], 12 if light else 16),
      'reply': c.get('reply', c['fg']), 'unread': mix(c['warn'], 6 if light else 9),
      'scrim': '#12121240' if light else 'rgba(0,0,0,.55)', 'shadow': '#00000014' if light else 'rgba(0,0,0,.45)',
      'glass': 'rgba(255,255,255,.9)' if light else f'color-mix(in srgb, {surface} 92%, transparent)',
    }
    css.append(f'[data-theme="{tid}"] {{\n' + ''.join(f'  --{k}: {x};\n' for k, x in v.items()) + f'  color-scheme: {kind};\n}}')
    meta.append(dict(id=tid, name=name, kind=kind, note=note, swatch=dict(bg=c['bg'], rail=c['bg2'], card=surface, line=c['line'], fg=c['fg'], fg3=c['fg3'], accent=c['accent'], ok=c['ok'], warn=c['warn'], err=c['err'])))

open(f'{out_dir}/themes.css', 'w', encoding='utf-8', newline='\n').write('\n'.join(css) + '\n')
ts = ('// Generated with themes.css from one palette table.\n'
      'export interface ThemeInfo { id: string; name: string; kind: \'light\' | \'dark\'; note: string; swatch: Record<\'bg\' | \'rail\' | \'card\' | \'line\' | \'fg\' | \'fg3\' | \'accent\' | \'ok\' | \'warn\' | \'err\', string> }\n'
      f'export const THEMES: ThemeInfo[] = {json.dumps(meta, indent=1)};\n')
open(f'{out_dir}/themes.data.ts', 'w', encoding='utf-8', newline='\n').write(ts)
print(len(meta), 'themes')
