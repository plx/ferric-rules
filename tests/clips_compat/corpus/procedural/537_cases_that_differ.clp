; CLIPS compares the values as they are written.
(deffunction pick ($?x)
  (switch (first$ ?x)
    (case 1 then integer)
    (case 1.0 then float)
    (case one then symbol)
    (case "one" then string)
    (case ?x then variable)
    (case $?x then multifield)
    (case (+ 1 2) then sum)
    (case (+ 2 1) then other)
    (case (progn$ (?f ?x) ?f) then last)
    (case (foreach ?f ?x ?f) then again)
    (default none)))
(defrule r
  =>
  (printout t (pick a) " " (pick a b) crlf)
  (printout t (switch (+ 1 2) (case (+ 1 1) then two) (case (+ 1 2) then three)) crlf))
