; CLIPS does not know what an ordered pattern binds, and the rule never fires.
(deftemplate t (slot s))
(deffacts start (o a) (t (s a)))
(defrule r (o $?y) (t (s :(eq 1 1)&$?y)) => (printout t never crlf))
(defrule s (o $?y) (t (s $?y|~$?y)) => (printout t second crlf))
(defrule last (declare (salience -1)) => (printout t last crlf))
