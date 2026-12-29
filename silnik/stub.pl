# Tworzy z protokołu Huba klasę z pustą obsługą każdego komunikatu; silnik.cpp nadpisuje tylko potrzebne.
undef $/; my $t = <>; $t =~ s{//[^\n]*}{}g; my ($b) = $t =~ /endpoint HubClient\s*\{(.*)\}/s or die "brak HubClient";
print "// Wygenerowane przez stub.pl\n#pragma once\n#define HUB_CLIENT_STUBS \\\n";
while ($b =~ /^\s*(\w+)\((.*?)\)\s*=\|/gm) { my ($n, $a) = ($1, $2); my ($d, $c, @p) = (0, ""); for (split //, $a) { $d++ if /</; $d-- if />/; if ($_ eq "," && !$d) { push @p, $c; $c = "" } else { $c .= $_ } } push @p, $c if $c =~ /\S/;
  s/\s+\w+\s*$//, s/^\s+// for @p; print "    virtual void $n(" . join(", ", @p) . ") override { } \\\n"; }
print "\n";
