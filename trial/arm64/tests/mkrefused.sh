#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# mkrefused.sh WORDS MODULE: the AnTT module that states that the model decodes none of the words.
{ echo 'from ArmTests.Testing use refused'; echo 'from std.Bool use true'; echo 'from std.Path use refl, ◌≡◌'; echo
  k=0; while read w; do echo "refuses$k : refused $w ≡ true"; echo "unfolding std.Option.Option-elim"; echo "refuses$k = refl"; k=$((k+1)); done < "$1"; }
