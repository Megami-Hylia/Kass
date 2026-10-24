import json,re,sys
from pathlib import Path
root=Path(__file__).resolve().parent.parent
p=root/'.local/discord.json'
value=input('Application ID pubblico di Kass (Invio per disattivare): ').strip()
if value and not re.fullmatch(r'\d{17,22}',value):
 print('ID non valido: usa Application ID, non il token del bot.');sys.exit(1)
p.parent.mkdir(exist_ok=True)
p.write_text(json.dumps({'enabled':bool(value),'application_id':value,'image_key':'kass_logo'},indent=2),encoding='utf8')
print('Configurazione salvata. Con Discord desktop e Kass aperti, si collega automaticamente.')
