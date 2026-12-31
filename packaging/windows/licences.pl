#!/usr/bin/env perl
# Writes the licences of every Rust library that's in Photos on Windows into one text, for the package: who made it asked for that.
#   cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-gnullvm | perl licences.pl > RUST-LIBRARIES.txt
# (Those only used for building or testing aren't in the program: they're left out, going by the list of `cargo tree`, whose lines
# "name version" are in the file that's named.)
use strict; use warnings; use JSON::PP; use File::Basename;
my $in = do { local $/; <STDIN> }; my $all = decode_json($in); my %used;
open my $t, '<', $ARGV[0] or die "which are used? $!"; while (<$t>) { $used{"$1 $2"} = 1 if /^(\S+) v(\S+)/ } close $t;
my (%texts, @list, @none);
for my $p (sort { $a->{name} cmp $b->{name} || $a->{version} cmp $b->{version} } @{$all->{packages}}) {
  next unless $used{"$p->{name} $p->{version}"} && $p->{source};
  (my $dir = $p->{manifest_path}) =~ s{\\}{/}g; $dir = dirname($dir);
  push @list, sprintf("%s %s  (%s)  %s", $p->{name}, $p->{version}, $p->{license} // "see its licence", $p->{repository} // '');
  opendir(my $d, $dir) or die "$dir: $!"; my @f = grep { /^(licen[cs]e|copying|copyright|notice|unlicense)/i && -f "$dir/$_" } readdir $d; closedir $d;
  push @none, "$p->{name} $p->{version} ($p->{license})" unless @f;
  for my $f (sort @f) { open my $h, '<:raw', "$dir/$f" or die; my $s = do { local $/; <$h> }; close $h; $s =~ s/\r//g; $s =~ s/\s+\z//; push @{$texts{$s}}, "$p->{name} $p->{version}" }
}
binmode STDOUT, ':raw';
print "The Rust libraries in DriveDeck Photos for Windows, and their licences\n\n", map { utf8::encode(my $l = $_); "$l\n" } @list;
print "\nThese came without the text of theirs, which is the usual one of that name:\n\n", map("$_\n", @none) if @none;
for my $s (sort { $texts{$a}[0] cmp $texts{$b}[0] || $a cmp $b } keys %texts) { print "\n", '=' x 80, "\n", join(', ', @{$texts{$s}}), "\n", '-' x 80, "\n$s\n" }
