# Transmission line reference cases

KiCad 17.4's unmodified transmission line calculators supplied the answers.
The subset keeps up to 25 cases per combination of track type, requested
quantity and whether KiCad found a solution. The input seed is 7.

To regenerate on Linux with GCC, set K to the release source's common directory
and run in Bash from this directory.

```bash
g++ -std=c++20 -O2 -I"$K" -I"$K/transline_calculations" generate.cpp \
  "$K"/transline_calculations/{microstrip,stripline,coupled_microstrip,coupled_stripline,transline_calculation_base,dielectric_djordjevic_sarkar}.cpp -o line-cases
./line-cases 4000 7 > all.txt
awk 'NF{k=$1" "$9" "$13; if(n[k]++<25) print}' all.txt > recorded.txt
```

Set BLOOD_LINE_CASES to the absolute path of all.txt to run the full set
through test-real.py. The default uses the 331 recorded cases.
