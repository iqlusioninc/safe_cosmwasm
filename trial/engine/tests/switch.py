"""switch.py: the switch's bytes as a C array, from the specs that the proof is about"""
import os, re
t = open(os.path.dirname(os.path.abspath(__file__)) + '/../../inside/wasmc/specs/Switch.antt').read()
b = [x for n in ('ENTER', 'HEAR', 'LEAVE') for x in re.findall(r'\d+', re.search(rf'\n{n} = \[(.*?)\]', t, re.S).group(1))]
print(f'static const uint8_t GO[{len(b)}] = {{{", ".join(b)}}};')
