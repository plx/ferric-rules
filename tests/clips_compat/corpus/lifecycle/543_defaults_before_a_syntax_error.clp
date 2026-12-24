; CLIPS evaluates the values of a static default once it has read all of them. An
; error among them prevents that, and one after the attribute does not.
(deffunction say (?x) (printout t "say " ?x crlf) ?x)
(defrule audited (audit ?what) => (printout t "audited " ?what crlf))
