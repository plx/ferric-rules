; An error in a reset that a rule asks for ends the rule as well.
(defrule again (declare (salience 5)) (go) => (printout t "again" crlf) (reset) (printout t "never" crlf))
(defrule positive (item ?x&:(> ?x 0)) => (printout t "positive " ?x crlf))
(defrule seen (item ?x) => (printout t "seen " ?x crlf))
(deffacts d (item 3) (item b) (item 4))
