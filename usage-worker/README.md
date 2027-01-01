# Zähler für anonyme Nutzerzahlen

Kleiner Cloudflare Worker mit D1-Datenbank. Er zählt pro Monat und Land, wie viele backtext-Installationen aktiv und wie viele neu sind. IP-Adressen und Kennungen werden nicht gespeichert.

## Einrichten

```bash
cd usage-worker
npx wrangler@4 login
npx wrangler@4 deploy                      # legt die Datenbank beim ersten Mal an
npx wrangler@4 secret put STATS_PASSWORD   # langes, zufälliges Passwort für die Auswertung
```

`deploy` zeigt die Adresse des Workers an, zum Beispiel `https://backtext-usage.<name>.workers.dev`. Danach in GitHub unter *Settings → Secrets and variables → Actions → Variables* die Variable `BACKTEXT_USAGE_ENDPOINT` mit dieser Adresse und angehängtem `/ping` anlegen. Ab dem nächsten Release zählt die App mit.

Die Auswertung liegt unter der Adresse des Workers ohne `/ping`. Der Benutzername ist beliebig.

## Was die Zahlen bedeuten

- Gezählt werden Installationen. Wer zwei Macs nutzt, zählt doppelt.
- Wer die Zählung abschaltet, fehlt. Die Zahlen sind also eine Untergrenze.
- Das Land kommt aus der IP-Adresse, bei einem VPN ist es das Land des VPN-Servers.
- „Insgesamt“ zählt jede Installation einmal, in dem Land, in dem sie zuerst gezählt wurde.
- Der Endpunkt ist öffentlich und nur gegen Massenanfragen gebremst. Jemand könnte die Zahlen absichtlich verfälschen.

## Lokal testen

```bash
npx wrangler@4 dev --var STATS_PASSWORD:test
curl -i -X POST localhost:8787/ping -d '{"month":"JJJJ-MM","new":true}'
```
