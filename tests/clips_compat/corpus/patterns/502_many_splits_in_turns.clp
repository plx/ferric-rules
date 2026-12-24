; Each pattern matches the fact in up to 91 ways. The patterns share their first
; multifield, so CLIPS takes the matches of all rules for one length of it before
; it tries the next shorter one.
(deffacts facts
  (key x)
  (key y)
  (row y x x y x x y x x y x x y x x y x x y x x y x x y x x y x x y x x y x x
       y x x y x x y x x y x x y x x y x x y x x y x x y x x y x x y x x y x x
       y x x y x x y x x y x x y x x y x x))

(defrule any-split
  (row $?a $?)
  =>
  (printout t "any " (length$ ?a) crlf))

(defrule before-x
  (row $?a x $?)
  =>
  (printout t "x " (length$ ?a) crlf))

(defrule before-key
  (key ?k)
  (row $?a ?k $?)
  =>
  (printout t ?k " " (length$ ?a) crlf))

(defrule before-y-x-end
  (row $?a y $?b x)
  =>
  (printout t "y-x " (length$ ?a) " " (length$ ?b) crlf))
