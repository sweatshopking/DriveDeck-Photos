#!/usr/bin/env perl
# Writes the licences of every Rust library that's in Photos on Windows into one text, for the package: who made it asked for that.
#   cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-gnullvm | perl licences.pl > RUST-LIBRARIES.txt
# (Those only used for building or testing aren't in the program: they're left out, going by the list of `cargo tree`, whose lines
# "name version" are in the file that's named.)
use strict; use warnings; use JSON::PP; use File::Basename; use File::Find;
# Some come without the text of their licence. These are from their makers' own repositories, as they are there, in the folder licences
# beside this; who made them stands in their sources. (Slint and drivedeck-core are used under the GPL-3.0, which is LICENSE.txt.)
my $texts = dirname(__FILE__) . '/licences';
my @from = (
  [qr/^accesskit(_|$)/ => 'AccessKit/accesskit', qw(accesskit-AUTHORS accesskit-LICENSE-APACHE accesskit-LICENSE-MIT accesskit-LICENSE.chromium)],
  [qr/^alloc-stdlib$/ => 'dropbox/rust-alloc-no-stdlib', 'alloc-no-stdlib-LICENSE'],
  [qr/^clipboard-win$/ => 'DoumanAsh/clipboard-win', 'clipboard-win-LICENSE'], [qr/^lyon_/ => 'nical/lyon', 'lyon-LICENSE-MIT'],
  [qr/^nom-language$/ => 'rust-bakery/nom', 'nom-LICENSE'], [qr/^rspolib$/ => 'mondeja/rspolib', 'rspolib-LICENSE'],
  [qr/^taffy$/ => 'DioxusLabs/taffy', 'taffy-LICENSE'], [qr/^tract-/ => 'sonos/tract', 'tract-LICENSE-MIT'],
  [qr/^turbojpeg-sys$/ => 'honzasp/rust-turbojpeg', qw(turbojpeg-LICENSE turbojpeg-UNLICENSE)],
  [qr/^(vtable|const-field-offset)(-macro)?$/ => 'slint-ui/slint', 'slint-MIT.txt'], [qr/^(i-slint-.*|slint(-macros)?|drivedeck-core)$/ => 'LICENSE.txt'],
);
sub text { open my $h, '<:raw', $_[0] or die "$_[0]: $!"; my $s = do { local $/; <$h> }; $s =~ s/\r//g; $s =~ s/\s+\z//; $s }
# every line in a library's own sources, and in these texts of its makers', that says whose it is, once
sub whose {
  my %seen;
  find({ no_chdir => 1, wanted => sub {
    return unless -f && m{\.(rs|slint|toml|c|h|cpp|glsl|frag|vert|js|ts|py)$|^\Q$texts\E/};
    for (grep !/<year>/, split /\n/, text($_)) { $seen{$1} = 1 if m{^[\s/*#!;-]*(?:SPDX-FileCopyrightText:\s*)?((?:Copyright\s+(?:\xc2\xa9|\(c\)|[12]\d{3})|\xc2\xa9)\s*\S.*?)[\s*/]*$}i }
  } }, @_);
  sort keys %seen;
}
my $in = do { local $/; <STDIN> }; my $all = decode_json($in); my %used;
open my $t, '<', $ARGV[0] or die "which are used? $!"; while (<$t>) { $used{"$1 $2"} = 1 if /^(\S+) v(\S+)/ } close $t;
my (%texts, @list, @none);
for my $p (sort { $a->{name} cmp $b->{name} || $a->{version} cmp $b->{version} } @{$all->{packages}}) {
  next unless $used{"$p->{name} $p->{version}"} && $p->{source};
  (my $dir = $p->{manifest_path}) =~ s{\\}{/}g; $dir = dirname($dir);
  push @list, sprintf("%s %s  (%s)  %s", $p->{name}, $p->{version}, $p->{license} // "see its licence", $p->{repository} // '');
  opendir(my $d, $dir) or die "$dir: $!"; my @f = grep { /^(licen[cs]e|copying|copyright|notice|unlicense)/i && -f "$dir/$_" } readdir $d; closedir $d;
  for my $f (sort @f) { push @{$texts{text("$dir/$f")}}, "$p->{name} $p->{version}" }
  next if @f;
  my ($how) = grep { $p->{name} =~ $_->[0] } @from or die "$p->{name} $p->{version} ($p->{license}) comes without its licence: get that from its repository, and name it in licences.pl\n";
  my (undef, $where, @theirs) = @$how;
  my @who = whose($dir, map "$texts/$_", @theirs); my $who = join '', map "    $_\n", @who;
  # (a library that doesn't say: who its package names as its makers, and only as that)
  unless (@who) { utf8::encode(my $a = join ', ', @{$p->{authors}}); $who = "    (nobody is named in it" . ($a ? "; its package names as its makers: $a" : '') . ")\n" }
  push @none, "$p->{name} $p->{version} ($p->{license}), " . (@theirs ? "text from https://github.com/$where below" : "text in $where") . "\n$who";
  push @{$texts{text("$texts/$_")}}, "$p->{name} $p->{version}" for @theirs;
}
binmode STDOUT, ':raw';
print "The Rust libraries in DriveDeck Photos for Windows, and their licences\n\n", map { utf8::encode(my $l = $_); "$l\n" } @list;
print "\nThese came without the text of theirs. Whose they are, as their own sources say it:\n\n", @none if @none;
for my $s (sort { $texts{$a}[0] cmp $texts{$b}[0] || $a cmp $b } keys %texts) { print "\n", '=' x 80, "\n", join(', ', @{$texts{$s}}), "\n", '-' x 80, "\n$s\n" }
