imux:
  user.present:
    - system: true
    - home: /var/lib/imux
    - createhome: false
    - shell: /bin/bash

/var/lib/imux:
  file.directory:
    - user: imux
    - group: imux
    - mode: '0700'
    - require:
      - user: imux

/usr/local/bin/imux:
  file.managed:
    - source: salt://imux/imux
    - mode: '0755'

# Not enabled: the boot script starts it, once the server has its key.
/etc/systemd/system/imux-relay.service:
  file.managed:
    - source: salt://imux/imux-relay.service
    - mode: '0644'

unattended-upgrades:
  pkg.installed: []

# What the boot script needs, found missing here and not on a server.
runs-here:
  cmd.run:
    - name: >-
        /usr/local/bin/imux --version &&
        command -v gcloud &&
        command -v systemd-creds &&
        systemd-analyze verify /etc/systemd/system/imux-relay.service
    - require:
      - file: /usr/local/bin/imux
      - file: /etc/systemd/system/imux-relay.service
