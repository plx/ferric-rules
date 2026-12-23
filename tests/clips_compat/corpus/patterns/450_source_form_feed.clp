;; Form feed is whitespace between constructs, tokens and commands, but not in a string.
;; Level: boundary
;; Covers: source-scanner, form-feed, deftemplate, deffacts, defrule, create$, eval

(deftemplate item(slotx))
(deffacts seed(item (x 1)) (pairab) (text "qr") (joined ab))
(defrule item (declare (salience 5))(item (x?x&:(>?x0))) => (printout t "item " ?x crlf))
(defrule pair (declare (salience 4))(pair?a?b)=>(printout t "pair " ?a "-" ?b crlf))
(defrule text (declare (salience 3)) (text ?s) => (printout t "text " (str-length ?s) crlf))
(defrule joined (declare (salience 2)) (joined $?all) => (printout t "joined " (length$ ?all) crlf))
; a comment runs past a form feed (this is not a construct)
(defrule numbers=>
(printout t "ff " (create$ 12 -34.55e6) crlf)
  (printout t "eval " (eval "(+12)") crlf))
