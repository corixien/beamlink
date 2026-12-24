# Erzeugt die Logo-Varianten: zwei verschränkte Kettenglieder ("Link").
def mark(a, b, gap, scale=1.0):
    # Glied A liegt links unten, Glied B rechts oben, beide 45° gedreht.
    def link(cx, color, w=104):
        return f'<rect x="{cx-200}" y="{512-128}" width="400" height="256" rx="128" fill="none" stroke="{color}" stroke-width="{w}"/>'
    A, B = 512-132, 512+132
    return f'''<g transform="translate(512 512) scale({scale}) rotate(-45) translate(-512 -512)">
  <defs>
    <mask id="cutA" maskUnits="userSpaceOnUse" x="0" y="0" width="1024" height="1024">
      <rect width="1024" height="1024" fill="white"/>
      <g clip-path="url(#top)">{link(B, "black", 104+2*gap)}</g>
    </mask>
    <mask id="cutB" maskUnits="userSpaceOnUse" x="0" y="0" width="1024" height="1024">
      <rect width="1024" height="1024" fill="white"/>
      <g clip-path="url(#bottom)">{link(A, "black", 104+2*gap)}</g>
    </mask>
    <clipPath id="top"><rect x="0" y="0" width="1024" height="512"/></clipPath>
    <clipPath id="bottom"><rect x="0" y="512" width="1024" height="512"/></clipPath>
  </defs>
  <g mask="url(#cutA)">{link(A, a)}</g>
  <g mask="url(#cutB)">{link(B, b)}</g>
</g>'''

def svg(body, bg=""):
    return f'<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">{bg}{body}</svg>'

BLUE, MINT = "#2F7BFF", "#00F08A"
open("icon.svg","w").write(svg(mark(BLUE, MINT, 30, 1.0), '<rect x="32" y="32" width="960" height="960" rx="270" fill="#000000"/>'))
open("android-fg.svg","w").write(svg(mark(BLUE, MINT, 30, 0.74)))
open("android-mono.svg","w").write(svg(mark("#FFFFFF", "#FFFFFF", 30, 0.74)))
open("manifest.json","w").write('{"default":"icon.svg","bg_color":"#000000","android_fg":"android-fg.svg","android_monochrome":"android-mono.svg","android_fg_scale":100}')
