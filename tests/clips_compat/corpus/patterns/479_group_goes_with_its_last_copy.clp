; A retraction goes through CLIPS's copies of the partial matches, the last one first.
; `(a ?) (b ?)` ends the group of `one` and goes on in that of `two`, whose join copies it
; first. What follows there from the copy is older than the one that `one` gets.
(defrule one (not (and (a ?) (b ?))) => (printout t "one" crlf))
(defrule two (not (and (a ?) (b ?) (b ?))) => (printout t "two" crlf))
(defrule after-one (go) (not (and (a ?) (b ?))) => (printout t "after one" crlf))
(defrule after-two (go) (not (and (a ?) (b ?) (b ?))) => (printout t "after two" crlf))
(defrule other (not (and (c ?) (d ?))) => (printout t "other" crlf))
(defrule twice (not (and (c ?) (c ?))) => (printout t "twice" crlf))
(deffacts d (go) (a 3) (b 3) (d 1) (c 1))
(defrule start (go) => (printout t "start" crlf))
