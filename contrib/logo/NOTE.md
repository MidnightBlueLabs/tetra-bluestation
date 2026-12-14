Logo colour: #265396

Logo may still be slightly updated, not a guaranteed final version

The python scripts help generate ascii art versions of the logo
for variable widths, and/or animate the logo to make a rotation.

Reference animation:

python logo_generate.py ./bluestation_noname.svg --width 70 --aspect 2.2 | tee ./logo_70.txt
python logo_animate.py ./logo_70.txt ./logo_sub_70.txt --mono --thickness 0.05 --time-print 1 --time-rotation 3 --time-sublogo 1 --fps 20


