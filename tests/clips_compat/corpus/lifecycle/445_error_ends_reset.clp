; An error in a condition ends the reset after the fact that led to it.
(defrule positive (item ?x&:(> ?x 0)) => (printout t "positive " ?x crlf))
(defrule other (other ?x) => (printout t "other " ?x crlf))
(deffacts first (item 1) (item b) (item 5))
(deffacts second (other 2))
